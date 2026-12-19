//! Your Medal coin on the dashboard, and the big one over the page.

use super::*;

/// Inter Tight, for the clip count on the coin's back.
const COIN_FONTS: [&[u8]; 2] = [include_bytes!("../../../assets/fonts/InterTight-Bold.ttf"), include_bytes!("../../../assets/fonts/InterTight-ExtraBold.ttf")];

/// Your picture as a 3D coin you can spin: drag it sideways (or click it to
/// flip it). Its back shows how many clips you've posted. Drawn by
/// `coin::draw` again each frame it turns. `big`: the enlarged one over the
/// dimmed page. Only the one showing is live (it turns, takes the mouse and
/// is drawn at its size); the other just shows the same picture, so the two
/// sizes never take turns redrawing it.
pub(super) fn coin(this: &mut AppView, u: &User, size: f32, big: bool, window: &mut gpui::Window, cx: &mut Context<AppView>) -> AnyElement {
    // Performance mode: a plain coin (no wings or rim stars), drawn once on
    // the CPU when it changes, no spinning or enlarging; a click flips it
    // straight to the other face.
    let perf = crate::ui::perf_mode();
    let focused = window.is_window_active();
    let live = big == (this.medal.coin_big && !perf);
    let sp = &mut this.medal.spin;
    if perf && sp.moving() {
        sp.angle = sp.target.unwrap_or_else(|| settle_face(sp.angle, sp.vel)).rem_euclid(360.);
        sp.vel = 0.;
        sp.target = None;
        sp.last = None;
    } else if !focused {
        sp.last = None;
    } else if live && sp.moving() {
        sp.step();
        window.request_animation_frame();
    }
    let dragging = sp.drag.is_some();
    let angle = sp.angle;

    // The face pictures, made in the background; again when your picture
    // arrives or the count changes.
    let pic = images::remote(&u.avatar, cx);
    // Medal's count; if its reply had none, the clips loaded so far ("50+"
    // while there are more pages).
    let n = match clip_total(this, u) {
        Some((c, true)) => count(c),
        Some((c, false)) => format!("{}+", count(c)),
        None => "–".to_string(),
    };
    let tier = crate::ui::coin::tier_for(clip_total(this, u).map(|(c, _)| c).unwrap_or(0));
    // Your handle on the back, left off in streamer mode (like the card).
    let handle = if this.settings.app.streamer_mode { String::new() } else { u.name.clone() };
    let key = format!("{}|{}|{n}|{tier}|{handle}|{perf}", u.avatar, pic.is_some());
    if this.medal.coin_key != key {
        this.medal.coin_key = key.clone();
        spawn_job(
            cx,
            move || {
                use crate::ui::coin;
                let front = pic.as_deref().and_then(coin::front_face).unwrap_or_else(coin::blank_face);
                let back = coin::back_face(&handle, &n, tier, &COIN_FONTS).unwrap_or_else(|| image::RgbaImage::from_pixel(coin::TEX, coin::TEX, image::Rgba([0xff, 0x5a, 0x3c, 255])));
                // No wings (or the stars on them) in performance mode: a
                // smaller picture to draw and no wings texture to keep.
                let wings = if perf { None } else { coin::wings(tier) };
                Ok(Arc::new(coin::Faces { front, back, tier, wings }))
            },
            move |this, r: anyhow::Result<Arc<crate::ui::coin::Faces>>, cx| {
                if let (true, Ok(faces)) = (this.medal.coin_key == key, r) {
                    this.medal.coin_faces = Some(faces);
                    // Drawn again with the new faces.
                    if let Some(drawn) = this.medal.coin_img.as_mut() {
                        drawn.0 = f32::NAN;
                    }
                    cx.notify();
                }
            },
        );
    }
    // Pictures replaced since the last frame: let go of them here, where
    // the window is to hand.
    for old in this.medal.coin_spare.drain(..) {
        let _ = window.drop_image(old);
    }
    // Ray traced in the background, one picture at a time: the page keeps
    // showing the newest one finished, and the next starts from wherever
    // the coin has got to by then. So rendering never waits on it, and it
    // never draws more than one frame's worth at once. Turns of under a
    // tenth of a degree aren't drawn again.
    let px_n = (size * window.scale_factor()).round().max(1.) as u32;
    let want = (angle * 10.).round() / 10.;
    if let (Some(faces), false, true, true) = (this.medal.coin_faces.clone(), this.medal.coin_busy, live, focused) {
        let stale = this.medal.coin_img.as_ref().map(|(a, p, _)| *a != want || *p != px_n).unwrap_or(true);
        // At most about 60 a second while it turns: a faster screen would
        // otherwise have it traced every refresh. Too soon: look again
        // next frame, so the last angle still gets drawn.
        let soon = this.medal.coin_started.map(|t| t.elapsed() < std::time::Duration::from_millis(16)).unwrap_or(false);
        if stale && soon {
            window.request_animation_frame();
        } else if stale {
            this.medal.coin_started = Some(std::time::Instant::now());
            this.medal.coin_busy = true;
            let used = faces.clone();
            spawn_job(
                cx,
                // On the GPU when it can be; on the CPU otherwise. Always the
                // CPU in performance mode, which then lets go of the GPU.
                move || {
                    if perf {
                        crate::ui::coin_gpu::release();
                        return Ok(crate::ui::coin::draw(&faces, want, px_n));
                    }
                    Ok(crate::ui::coin_gpu::draw(&faces, want, px_n).unwrap_or_else(|| crate::ui::coin::draw(&faces, want, px_n)))
                },
                move |this, r: anyhow::Result<image::RgbaImage>, cx| {
                    this.medal.coin_busy = false;
                    let Ok(pixels) = r else { return };
                    // Made from faces since replaced: shown, but drawn again.
                    let current = this.medal.coin_faces.as_ref().map(|f| Arc::ptr_eq(f, &used)).unwrap_or(false);
                    let picture = Arc::new(gpui::RenderImage::new([image::Frame::new(pixels)]));
                    if let Some((_, _, old)) = this.medal.coin_img.replace((if current { want } else { f32::NAN }, px_n, picture)) {
                        this.medal.coin_spare.push(old);
                    }
                    cx.notify();
                },
            );
        }
    }
    // With wings the picture is wider and taller than the coin, spilling
    // out round it (the coin keeps its place in the layout).
    let (l, t, w, h) = this.medal.coin_faces.as_deref().map(crate::ui::coin::picture_rect).unwrap_or((0., 0., 1., 1.));
    let drawn: AnyElement = match &this.medal.coin_img {
        Some((_, _, picture)) => img(picture.clone()).absolute().left(px(size * l)).top(px(size * t)).w(px(size * w)).h(px(size * h)).into_any_element(),
        None => div().size(px(size)).rounded(px(size)).bg(rgb(PANEL_2)).into_any_element(),
    };
    // While dragging, follow the mouse anywhere in the window.
    let watcher = dragging.then(|| {
        let entity = cx.entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let e = entity.clone();
                window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, _, cx| {
                    if phase != gpui::DispatchPhase::Capture {
                        return;
                    }
                    e.update(cx, |this, cx| {
                        if ev.pressed_button == Some(MouseButton::Left) {
                            coin_move(this, f32::from(ev.position.x), cx);
                        } else {
                            coin_up(this, cx);
                        }
                    });
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, _, cx| {
                    if phase == gpui::DispatchPhase::Capture && ev.button == MouseButton::Left {
                        e.update(cx, |this, cx| coin_up(this, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
    });
    // On the small coin: a button to see it big.
    let enlarge = (!big && live && !perf).then(|| {
        div()
            .id("coin-enlarge")
            .absolute()
            .right(px(-6.))
            .bottom(px(-2.))
            .size(px(28.))
            .rounded(px(14.))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(PANEL_2))
            .border_1()
            .border_color(rgb(BORDER_2))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(BORDER_2)))
            .child(icon("maximize", 13., rgb(SOFT)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                this.medal.coin_big = true;
                // Focused, so Esc reaches the app's keys to close it.
                this.focus.focus(window);
                cx.notify();
            }))
    });
    div()
        .id(if big { "coin-big" } else { "coin" })
        .relative()
        .size(px(size))
        // Room above for wings that sweep up past the coin.
        .mt(px((-t * size - 16.).max(0.)))
        .flex_none()
        .when(live && dragging, |d| d.cursor_grabbing())
        .when(live && !dragging, |d| d.cursor_grab())
        .child(drawn)
        .children(live.then_some(watcher).flatten())
        .children(enlarge)
        .when(live, |d| {
            d.on_mouse_down(MouseButton::Left, cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                let sp = &mut this.medal.spin;
                if crate::ui::perf_mode() {
                    // Straight to the other face, no turning in between.
                    sp.angle = ((sp.angle / 180.).round() * 180. + 180.).rem_euclid(360.);
                    sp.vel = 0.;
                    sp.target = None;
                    sp.last = None;
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                sp.drag = Some((f32::from(e.position.x), std::time::Instant::now()));
                sp.dragged = 0.;
                sp.vel = 0.;
                sp.target = None;
                sp.last = None;
                // Not a click on the dimmed page behind the big one.
                cx.stop_propagation();
                cx.notify();
            }))
        })
        .into_any_element()
}

/// Closes the enlarged coin (Esc); `false` if it wasn't open.
pub fn close_big_coin(this: &mut AppView) -> bool {
    let open = this.medal.coin_big;
    this.medal.coin_big = false;
    this.medal.spin.drag = None;
    open
}

/// The coin enlarged over the dimmed page, to spin it big: drag to spin,
/// click to flip; click outside it or the close button to go back.
pub(super) fn coin_overlay(this: &mut AppView, u: &User, window: &mut gpui::Window, cx: &mut Context<AppView>) -> AnyElement {
    let vp = window.viewport_size();
    let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
    // As big as fits with room for the wings and the badge under it.
    let (_, _, pw, ph) = this.medal.coin_faces.as_deref().map(crate::ui::coin::picture_rect).unwrap_or((0., 0., 1., 1.));
    let size = (vw * 0.82 / pw).min(vh * 0.62 / ph).clamp(120., 560.);
    let close = |this: &mut AppView, cx: &mut Context<AppView>| {
        this.medal.coin_big = false;
        // Let go of a drag in progress, so the small coin doesn't think
        // it's still being held.
        this.medal.spin.drag = None;
        cx.notify();
    };
    let backdrop = div()
        .id("coin-backdrop")
        .w(px(vw))
        .h(px(vh))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(18.))
        .bg(gpui::rgba(0x000000c0))
        .occlude()
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| close(this, cx)))
        .child(
            div()
                .id("coin-big-close")
                .absolute()
                .top(px(20.))
                .right(px(20.))
                .size(px(36.))
                .rounded(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(PANEL_2))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(BORDER_2)))
                .child(icon("x", 16., rgb(TEXT)))
                .on_click(cx.listener(move |this, _, _, cx| close(this, cx))),
        )
        .child(
            // The coin and its badge: clicks here don't close it.
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(18.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(coin(this, u, size, true, window, cx))
                .children(tier_badge(this, u))
                .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child("Drag to spin · click to flip · Esc to close")),
        );
    gpui::deferred(gpui::anchored().position(gpui::point(px(0.), px(0.))).child(backdrop)).with_priority(3).into_any_element()
}

/// How many clips you've posted on Medal: Medal's count, else the clips
/// loaded so far. `true` when it's exact (not "at least").
fn clip_total(this: &AppView, u: &User) -> Option<(i64, bool)> {
    if let Some(c) = this.medal.test_clips {
        return Some((c, true));
    }
    match &this.medal.mine {
        _ if u.clips > 0 => Some((u.clips, true)),
        Load::Ready(v) => Some((v.len() as i64, this.medal.all_loaded[Tab::Mine as usize])),
        _ => None,
    }
}

/// For testing (debug builds only): a button per tier that shows the coin
/// and badge as if you had that many clips, and "Real" to go back.
pub(super) fn test_tiers(this: &AppView, cx: &mut Context<AppView>) -> Option<AnyElement> {
    use crate::ui::coin::TIERS;
    if !cfg!(debug_assertions) {
        return None;
    }
    // A count partway into each tier, so the progress bar shows too.
    let pick = |i: usize| match TIERS.get(i + 1) {
        Some(next) => TIERS[i].min + (next.min - TIERS[i].min) * 2 / 5,
        None => TIERS[i].min + 204,
    };
    let chip = |id: SharedString, label: SharedString, color: u32, on: bool, clips: Option<i64>| {
        div()
            .id(id)
            .px(px(7.))
            .py(px(2.))
            .rounded(px(99.))
            .border_1()
            .border_color(rgb(if on { color } else { BORDER_2 }))
            .text_size(px(11.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(rgb(if on { color } else { MUTED }))
            .cursor_pointer()
            .hover(|s| s.text_color(rgb(color)))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.medal.test_clips = clips;
                cx.notify();
            }))
    };
    let mut row = div().flex().flex_wrap().justify_center().gap(px(4.)).child(chip("test-tier-real".into(), "Real".into(), TEXT, this.medal.test_clips.is_none(), None));
    for (i, t) in TIERS.iter().enumerate() {
        let clips = pick(i);
        let on = this.medal.test_clips.map(crate::ui::coin::tier_for) == Some(i);
        row = row.child(chip(format!("test-tier-{i}").into(), t.name.into(), t.color, on, Some(clips)));
    }
    Some(div().flex().flex_col().items_center().gap(px(4.)).child(div().text_size(px(10.)).text_color(rgb(MUTED)).child("Test tier (debug build)")).child(row).into_any_element())
}

/// Under the coin: its tier, and how far it is to the next one.
pub(super) fn tier_badge(this: &AppView, u: &User) -> Option<AnyElement> {
    use crate::ui::coin::{tier_for, TIERS};
    let (clips, _) = clip_total(this, u)?;
    let i = tier_for(clips);
    let t = &TIERS[i];
    let next = TIERS.get(i + 1);
    let (frac, note) = match next {
        Some(nx) => {
            let span = (nx.min - t.min).max(1) as f32;
            (((clips - t.min) as f32 / span).clamp(0., 1.), format!("{} more to {}", count(nx.min - clips), nx.name))
        }
        None => (1., "Top tier".to_string()),
    };
    const BAR_W: f32 = 180.;
    Some(
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .py(px(3.))
                    .rounded(px(99.))
                    .border_1()
                    .border_color(rgb(t.color))
                    .text_color(rgb(t.color))
                    .text_size(px(12.))
                    .font_weight(gpui::FontWeight::EXTRA_BOLD)
                    .child(icon("star-filled", 12., rgb(t.color)))
                    .child(format!("{} coin", t.name)),
            )
            .child(
                div()
                    .w(px(BAR_W))
                    .h(px(4.))
                    .rounded(px(2.))
                    .bg(rgb(BORDER_2))
                    .child(div().h_full().w(px(BAR_W * frac)).rounded(px(2.)).bg(rgb(t.color))),
            )
            .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(note))
            .into_any_element(),
    )
}

/// Degrees the coin turns for each pixel the mouse moves.
const COIN_DEG_PER_PX: f32 = 1.3;

fn coin_move(this: &mut AppView, x: f32, cx: &mut Context<AppView>) {
    let sp = &mut this.medal.spin;
    let Some((last_x, last_t)) = sp.drag else { return };
    let now = std::time::Instant::now();
    let dt = now.duration_since(last_t).as_secs_f32().max(0.001);
    let turn = (x - last_x) * COIN_DEG_PER_PX;
    sp.angle += turn;
    // Smoothed, so one jumpy event doesn't decide the spin.
    sp.vel = sp.vel * 0.6 + turn / dt * 0.4;
    sp.dragged += (x - last_x).abs();
    sp.drag = Some((x, now));
    cx.notify();
}

fn coin_up(this: &mut AppView, cx: &mut Context<AppView>) {
    let sp = &mut this.medal.spin;
    let Some((_, last_t)) = sp.drag.take() else { return };
    sp.last = None;
    if sp.dragged < 3. {
        // A click: flip it over.
        sp.vel = 0.;
        sp.flip();
        cx.notify();
        return;
    }
    if last_t.elapsed().as_millis() > 80 {
        // Held still before letting go: no spin.
        sp.vel = 0.;
    }
    sp.vel = sp.vel.clamp(-2400., 2400.);
    sp.target = None;
    cx.notify();
}
