//! Groups: the user's own sets of clips, like "Aces", "Funny" or "Ranked".
//! A row of chips under the Clips page's filters shows one group at a time.
//! Clips join from their menu, from Select, or carried by their picture
//! onto a chip.
//! A new group pops in, a chip lights up when picked and ripples when clips
//! join it, and the grid fades over to the group's clips.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{anchored, canvas, deferred, div, prelude::*, px, Animation, AnimationExt, AnyElement, Bounds, Context, Div, Focusable, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Stateful, Window};

use super::icons::icon;
use super::settings_page::{animating, drop_in, mix};
use super::theme::*;
use super::AppView;
use crate::library::{Clip, Group, GROUP_COLORS};

/// The Groups row's state.
#[derive(Default)]
pub struct GroupsUi {
    /// The name box, while a group is being named.
    naming: Option<Naming>,
    /// A group's right-click menu: the group and where the mouse was.
    menu: Option<(String, Point<Pixels>)>,
    /// Delete was clicked once in that menu; a second click deletes.
    confirm_delete: bool,
    /// Which select bar's "Group" menu is open (the page's, or the one
    /// floating at the bottom once it's scrolled away).
    pick_open: Option<Bar>,
    /// Where each select bar's "Group" button is (its menu opens under it, or over it).
    pick_btn: [Rc<Cell<Option<Bounds<Pixels>>>>; 2],
    /// The window's height when the Clips page was last drawn.
    viewport_h: f32,
    /// Groups made a moment ago (they pop in): a count, so each plays anew, and when.
    born: HashMap<String, (u32, Instant)>,
    /// Groups that just got clips (a ripple): a count and when.
    pulse: HashMap<String, (u32, Instant)>,
    /// The group picked before and now, a count and when: those two chips fade over.
    switch: Option<(Option<String>, Option<String>, u32, Instant)>,
    /// A count for every animation above, so each has its own id.
    n: u32,
    /// Each chip clips can be dropped on, and where it was last drawn.
    spots: Rc<RefCell<Vec<(Target, Bounds<Pixels>)>>>,
    /// The chip carried clips are over, and a count for its glow.
    hover: Option<(Target, u32)>,
}

/// A chip that carried clips can be dropped on.
#[derive(Clone, PartialEq, Debug)]
pub enum Target {
    Group(String),
    /// "New group": a group that starts with the dropped clips.
    New,
}

/// A group being named: a new one (`id` None) or one being renamed, and
/// the clips a new group starts with.
struct Naming {
    id: Option<String>,
    clips: Vec<PathBuf>,
    place: Place,
}

/// The select bar at the top of the Clips page, or the one floating at the
/// bottom once that's scrolled away.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Bar {
    Page,
    Floating,
}

/// Where the name box shows.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// In the Groups row.
    Row,
    /// In a clip's menu.
    ClipMenu,
    /// In the select bar's "Group" menu.
    Select,
}

const CHIP_H: f32 = 32.;
/// The select bar's "Group" menu's tallest height (it scrolls past this).
const PICK_H: f32 = 320.;
/// The name box's width in the Groups row.
const NAME_W: f32 = 220.;
const POP_TIME: Duration = Duration::from_millis(380);
const LIGHT_TIME: Duration = Duration::from_millis(200);
const RIPPLE_TIME: Duration = Duration::from_millis(650);
const GRID_FADE_TIME: Duration = Duration::from_millis(260);
const GLOW_TIME: Duration = Duration::from_millis(140);

fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

/// Overshoots a little before settling (for the dot's pop).
fn ease_back(t: f32) -> f32 {
    let (c1, u) = (1.70158, t - 1.);
    1. + (c1 + 1.) * u.powi(3) + c1 * u.powi(2)
}

impl GroupsUi {
    /// The window's height, for the select bar's menu to open where it fits.
    pub fn set_viewport_h(&mut self, h: f32) {
        self.viewport_h = h;
    }

    fn next(&mut self) -> u32 {
        self.n = self.n.wrapping_add(1);
        self.n
    }

    /// The floating select bar came or went: an open "Group" menu moves to
    /// the bar that's showing.
    pub fn bar_shown(&mut self, bar: Bar) {
        if self.pick_open.is_some() {
            self.pick_open = Some(bar);
        }
    }
}

/// An animation that started at `at` and is still playing (`time` long).
/// Once over, nothing is animated: coming back to the page, or a click that
/// changes the chips around it, doesn't play it again.
fn playing<T>(entry: Option<&(T, Instant)>, time: Duration) -> Option<&T> {
    entry.filter(|(_, at)| animating() && at.elapsed() < time).map(|(k, _)| k)
}

/// Shows only the clips in group `id` (None: every clip).
fn pick(this: &mut AppView, id: Option<String>) {
    if this.filter_group == id {
        return;
    }
    let n = this.groups_ui.next();
    this.groups_ui.switch = Some((this.filter_group.clone(), id.clone(), n, Instant::now()));
    this.filter_group = id;
}

/// Puts clips in a group, with a ripple on its chip and a notice.
fn add_to(this: &mut AppView, paths: &[PathBuf], id: &str, cx: &mut Context<AppView>) {
    let n = this.library.set_in_group(paths, id, true);
    let name = this.library.group(id).map(|g| g.name.clone()).unwrap_or_default();
    let k = this.groups_ui.next();
    this.groups_ui.pulse.insert(id.to_string(), (k, Instant::now()));
    match n {
        0 => this.notify(if paths.len() == 1 { format!("Already in {name}") } else { format!("All already in {name}") }, true, cx),
        1 => this.notify(format!("Added to {name}"), true, cx),
        n => this.notify(format!("{n} clips added to {name}"), true, cx),
    }
}

/// Opens the name box: for a new group, or to rename group `id`.
/// The chip at `p` (window coordinates), if clips can be dropped there.
/// Only the part of the row that's on screen counts.
pub fn target_at(this: &AppView, p: Point<Pixels>) -> Option<Target> {
    let view = this.scroll.handle.bounds();
    if !view.contains(&p) {
        return None;
    }
    this.groups_ui.spots.borrow().iter().find(|(_, b)| b.contains(&p)).map(|(t, _)| t.clone())
}

/// The middle of a chip, where dropped clips go.
pub fn target_middle(this: &AppView, t: &Target) -> Option<(f32, f32)> {
    let spots = this.groups_ui.spots.borrow();
    let b = spots.iter().find(|(k, _)| k == t)?.1;
    Some((f32::from(b.origin.x + b.size.width / 2.), f32::from(b.origin.y + b.size.height / 2.)))
}

/// Carried clips moved over `t` (or off every chip): it glows. True if that changed.
pub fn set_hover(this: &mut AppView, t: Option<Target>) -> bool {
    if this.groups_ui.hover.as_ref().map(|h| &h.0) == t.as_ref() {
        return false;
    }
    let n = this.groups_ui.next();
    this.groups_ui.hover = t.map(|t| (t, n));
    true
}

/// Carried clips were dropped on `t`.
pub fn drop_on(this: &mut AppView, t: Target, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<AppView>) {
    match t {
        Target::Group(id) => add_to(this, &paths, &id, cx),
        Target::New => start_naming(this, None, paths, Place::Row, window, cx),
    }
}

/// Records where a chip is drawn, for dropping clips on it.
fn spot(this: &AppView, t: Target) -> impl IntoElement {
    let spots = this.groups_ui.spots.clone();
    canvas(move |b, _, _| spots.borrow_mut().push((t, b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}

/// The glow around a chip that carried clips are over.
fn glow(this: &AppView, t: &Target, color: u32) -> Option<AnyElement> {
    let (_, n) = this.groups_ui.hover.as_ref().filter(|h| &h.0 == t)?;
    let ring = div().absolute().top(px(-4.)).left(px(-4.)).right(px(-4.)).bottom(px(-4.)).rounded(px(99.)).border_2().border_color(rgb(color));
    Some(if animating() {
        ring.with_animation(SharedString::from(format!("grp-glow-{n}")), Animation::new(GLOW_TIME), |d, t| {
            let e = ease_out(t);
            let o = 2. * e - 4.;
            d.opacity(e).top(px(o)).left(px(o)).right(px(o)).bottom(px(o))
        })
        .into_any_element()
    } else {
        ring.into_any_element()
    })
}

fn start_naming(this: &mut AppView, id: Option<String>, clips: Vec<PathBuf>, place: Place, window: &mut Window, cx: &mut Context<AppView>) {
    let name = id.as_deref().and_then(|i| this.library.group(i)).map(|g| g.name.clone()).unwrap_or_default();
    this.group_name.update(cx, |input, cx| {
        input.set_text(&name, cx);
        input.select_everything(cx);
    });
    this.group_name.read(cx).focus_handle(cx).focus(window);
    this.groups_ui.naming = Some(Naming { id, clips, place });
    this.groups_ui.menu = None;
    cx.notify();
}

/// Enter in the name box: makes the group (with its clips) or renames it.
/// An empty name changes nothing.
pub fn submit_name(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) {
    let Some(naming) = this.groups_ui.naming.take() else { return };
    let name = this.group_name.read(cx).text().trim().to_string();
    if !name.is_empty() {
        match naming.id {
            Some(id) => this.library.rename_group(&id, &name),
            None => {
                let id = this.library.add_group(&name);
                let k = this.groups_ui.next();
                this.groups_ui.born.insert(id.clone(), (k, Instant::now()));
                if naming.clips.is_empty() {
                    pick(this, Some(id));
                } else {
                    add_to(this, &naming.clips, &id, cx);
                }
            }
        }
    }
    if naming.place != Place::Row {
        super::clips::close_menus(this);
    }
    // The keys go back to the page.
    this.focus.focus(window);
    cx.notify();
}

/// Esc: closes the name box or a group menu. True if one was open.
pub fn escape(this: &mut AppView) -> bool {
    let open = this.groups_ui.naming.is_some() || this.groups_ui.menu.is_some() || this.groups_ui.pick_open.is_some();
    close(this);
    open
}

/// Closes the name box and the groups' menus.
pub fn close(this: &mut AppView) {
    let ui = &mut this.groups_ui;
    ui.naming = None;
    ui.menu = None;
    ui.pick_open = None;
    ui.confirm_delete = false;
}

/// Select ended: its "Group" menu (and a name box in it) closes.
pub fn close_pick(this: &mut AppView) {
    this.groups_ui.pick_open = None;
    if this.groups_ui.naming.as_ref().is_some_and(|n| n.place == Place::Select) {
        this.groups_ui.naming = None;
    }
}

/// A clip's menu closed: a name box in it goes with it.
pub fn clip_menu_closed(this: &mut AppView) {
    if this.groups_ui.naming.as_ref().is_some_and(|n| n.place == Place::ClipMenu) {
        this.groups_ui.naming = None;
    }
}

/// A group was deleted, or a clip filter cleared: the page shows every clip.
pub fn clear_filter(this: &mut AppView) {
    pick(this, None);
}

/// The name box, with the group's colour dot before it (the caller sets its
/// width). Enter keeps the name, Esc or a click elsewhere leaves it (a
/// click elsewhere keeps a name that was typed, in the Groups row).
fn name_field(this: &AppView, color: u32, cx: &mut Context<AppView>) -> Stateful<Div> {
    let place = this.groups_ui.naming.as_ref().map(|n| n.place).unwrap_or(Place::Row);
    div()
        .id("group-name")
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(CHIP_H))
        .pl(px(12.))
        .pr(px(4.))
        .rounded(px(99.))
        .bg(rgb(SURFACE))
        .border_1()
        .border_color(rgb(color))
        .child(div().size(px(8.)).flex_none().rounded(px(99.)).bg(rgb(color)))
        .child(div().flex_1().min_w(px(0.)).text_size(px(13.)).child(this.group_name.clone()))
        .child(
            div()
                .id("group-name-ok")
                .size(px(24.))
                .flex_none()
                .rounded(px(99.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(PANEL_2)))
                .child(icon("check", 14., rgb(TEXT)))
                .on_click(cx.listener(|this, _, window, cx| submit_name(this, window, cx))),
        )
        .when(place == Place::Row, |d| {
            d.on_mouse_down_out(cx.listener(|this, _, window, cx| {
                if this.group_name.read(cx).text().trim().is_empty() {
                    this.groups_ui.naming = None;
                    cx.notify();
                } else {
                    submit_name(this, window, cx);
                }
            }))
        })
}

/// The colour a new group gets (as `add_group` picks it).
fn next_color(this: &AppView) -> u32 {
    let groups = &this.library.groups;
    GROUP_COLORS.iter().copied().find(|c| !groups.iter().any(|g| g.color == *c)).unwrap_or(GROUP_COLORS[groups.len() % GROUP_COLORS.len()])
}

/// The Groups row: "All", a chip per group (with its clip count), and
/// "New group". Right-click a chip for Rename, its colour and Delete.
pub fn row(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    // A group that was deleted (or a filter for one that's gone): every clip.
    if this.filter_group.as_ref().is_some_and(|id| this.library.group(id).is_none()) {
        clear_filter(this);
    }
    let naming_new_here = this.groups_ui.naming.as_ref().is_some_and(|n| n.id.is_none() && n.place == Place::Row);
    // Drawn again below: each chip puts its place back.
    this.groups_ui.spots.borrow_mut().clear();
    let mut row = div().flex().flex_wrap().items_center().gap(px(8.));
    let groups = this.library.groups.clone();
    if !groups.is_empty() {
        let all = this.library.clips.len();
        row = row.child(chip(this, None, "All".into(), all, MUTED, cx));
    }
    for g in &groups {
        let renaming = this.groups_ui.naming.as_ref().is_some_and(|n| n.id.as_deref() == Some(&g.id) && n.place == Place::Row);
        if renaming {
            row = row.child(name_field(this, g.color, cx).w(px(NAME_W)));
            continue;
        }
        let n = this.library.group_count(&g.id);
        row = row.child(chip(this, Some(g), g.name.clone(), n, g.color, cx));
    }
    if naming_new_here {
        let color = next_color(this);
        row = row.child(drop_in(name_field(this, color, cx).w(px(NAME_W)), "group-new"));
    } else {
        let over = this.groups_ui.hover.as_ref().is_some_and(|h| h.0 == Target::New);
        row = row.child(new_chip(groups.is_empty(), over, cx).child(spot(this, Target::New)).children(glow(this, &Target::New, ACCENT)));
    }
    row.into_any_element()
}

/// A group's chip (or "All", when `g` is None).
fn chip(this: &mut AppView, g: Option<&Group>, name: String, n: usize, color: u32, cx: &mut Context<AppView>) -> AnyElement {
    let id = g.map(|g| g.id.clone());
    let key = id.clone().unwrap_or_else(|| "all".into());
    let on = this.filter_group == id;
    let target = id.clone().map(Target::Group);
    let over = target.is_some() && this.groups_ui.hover.as_ref().map(|h| &h.0) == target.as_ref();
    let ui = &this.groups_ui;
    // Picked a moment ago, or left: it fades between its two looks.
    let fade = ui.switch.as_ref().filter(|(from, to, _, at)| (from == &id || to == &id) && animating() && at.elapsed() < LIGHT_TIME).map(|s| s.2);
    let born = g.and_then(|g| playing(ui.born.get(&g.id), POP_TIME).copied());
    let ripple = g.and_then(|g| playing(ui.pulse.get(&g.id), RIPPLE_TIME).copied());
    let lit_bg = if g.is_some() { mix(PANEL, color, 0.24) } else { PANEL_2 };
    let lit_border = if g.is_some() { color } else { TEXT };
    let look = move |d: Stateful<Div>, lit: f32| {
        d.bg(rgb(mix(SURFACE, lit_bg, lit))).border_color(rgb(mix(BORDER_2, lit_border, lit))).text_color(rgb(mix(SOFT, TEXT, lit)))
    };
    let base = div()
        .id(SharedString::from(format!("grp-{key}")))
        .relative()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(CHIP_H))
        .px(px(12.))
        .rounded(px(99.))
        .border_1()
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .when(!on, |d| d.hover(move |s| s.border_color(rgb(mix(BORDER_2, lit_border, 0.6)))))
        .children(target.clone().map(|t| spot(this, t)))
        .children(target.as_ref().and_then(|t| glow(this, t, color)))
        .when(g.is_some(), |d| {
            let dot = div().size(px(8.)).flex_none().rounded(px(99.)).bg(rgb(color));
            d.child(match born {
                // A new group's dot pops in, overshooting a little.
                Some(k) => dot.with_animation(SharedString::from(format!("grp-dot-{key}-{k}")), Animation::new(POP_TIME), |d, t| d.size(px(8. * ease_back(t).max(0.)))).into_any_element(),
                None => dot.into_any_element(),
            })
        })
        .child(name)
        .child(div().text_color(rgb(MUTED)).font_weight(gpui::FontWeight::MEDIUM).child(n.to_string()))
        // Right-click: Rename, its colour and Delete.
        .when_some(id.clone(), |d, gid| {
            d.on_mouse_down(MouseButton::Right, cx.listener({
                    let gid = gid.clone();
                    move |this, e: &MouseDownEvent, _, cx| {
                        super::clips::close_menus(this);
                        this.groups_ui.menu = Some((gid.clone(), e.position));
                        this.groups_ui.confirm_delete = false;
                        cx.notify();
                    }
                }))
        })
        .on_click(cx.listener({
            let id = id.clone();
            move |this, _, _, cx| {
                // Clicking the picked group again goes back to every clip.
                let to = if this.filter_group == id { None } else { id.clone() };
                pick(this, to);
                cx.notify();
            }
        }))
        // Clips just joined: a ring spreads out from the chip and fades.
        .children(ripple.map(|k| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .rounded(px(99.))
                .border_2()
                .border_color(rgb(color))
                .with_animation(SharedString::from(format!("grp-ripple-{key}-{k}")), Animation::new(RIPPLE_TIME), |d, t| {
                    let e = ease_out(t);
                    d.top(px(-6. * e)).left(px(-6. * e)).right(px(-6. * e)).bottom(px(-6. * e)).opacity(1. - e)
                })
        }));
    let el: AnyElement = match fade {
        Some(k) => base
            .with_animation(SharedString::from(format!("grp-light-{key}-{k}")), Animation::new(LIGHT_TIME), move |d, t| {
                let e = ease_out(t);
                look(d, if on { e } else { 1. - e })
            })
            .into_any_element(),
        None => look(base, if on || over { 1. } else { 0. }).into_any_element(),
    };
    match born {
        // A new group rises into place as it fades in.
        Some(k) => div()
            .child(el)
            .with_animation(SharedString::from(format!("grp-born-{key}-{k}")), Animation::new(POP_TIME), |d, t| {
                let e = ease_out(t);
                d.opacity(e).mt(px(10. * (1. - e)))
            })
            .into_any_element(),
        None => el,
    }
}

/// "New group": opens the name box in its place.
fn new_chip(first: bool, over: bool, cx: &mut Context<AppView>) -> Stateful<Div> {
    let scenic = has_scenic_bg();
    let fg = if over { TEXT } else if scenic { SOFT } else { MUTED };
    div()
        .relative()
        .id("grp-new")
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(CHIP_H))
        .px(px(12.))
        .rounded(px(99.))
        .when(scenic, |d| d.bg(rgba((PANEL << 8) | 0xb8)))
        .border_1()
        .border_dashed()
        .border_color(rgb(if over { ACCENT } else { BORDER_2 }))
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(fg))
        .cursor_pointer()
        .hover(|s| s.text_color(rgb(TEXT)).border_color(rgb(MUTED)))
        .child(icon("plus", 14., rgb(fg)))
        .child(if first { "New group" } else { "New" })
        .on_click(cx.listener(|this, _, window, cx| start_naming(this, None, Vec::new(), Place::Row, window, cx)))
}

/// A group's right-click menu: Rename, its colour, and Delete.
pub fn menu(this: &mut AppView, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let (id, at) = this.groups_ui.menu.clone()?;
    let Some(g) = this.library.group(&id).cloned() else {
        this.groups_ui.menu = None;
        return None;
    };
    let confirm = this.groups_ui.confirm_delete;
    let item = |key: &'static str, ic: &'static str, label: String, color: u32| {
        div()
            .id(key)
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(36.))
            .px(px(10.))
            .rounded(px(8.))
            .text_size(px(14.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(rgb(color))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(BORDER)))
            .child(icon(ic, 16., rgb(color)))
            .child(label)
    };
    let mut swatches = div().flex().gap(px(6.)).px(px(10.)).py(px(8.));
    for c in GROUP_COLORS {
        let picked = g.color == c;
        let gid = g.id.clone();
        swatches = swatches.child(
            div()
                .id(SharedString::from(format!("grp-color-{c:06x}")))
                .size(px(20.))
                .flex_none()
                .rounded(px(99.))
                .bg(rgb(c))
                .cursor_pointer()
                .border_2()
                .border_color(if picked { gpui::Hsla::from(rgb(TEXT)) } else { gpui::transparent_black() })
                .hover(|s| s.opacity(0.8))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.library.set_group_color(&gid, c);
                    cx.notify();
                })),
        );
    }
    let gid = g.id.clone();
    let gid2 = g.id.clone();
    let panel = div()
        .id("group-menu")
        .w(px(232.))
        .p(px(6.))
        .rounded(px(12.))
        .bg(rgb(PANEL_2))
        .border_1()
        .border_color(rgb(BORDER))
        .shadow_lg()
        .flex()
        .flex_col()
        .occlude()
        .child(item("grp-rename", "pencil", "Rename".into(), TEXT).on_click(cx.listener(move |this, _, window, cx| start_naming(this, Some(gid.clone()), Vec::new(), Place::Row, window, cx))))
        .child(swatches)
        .child(item("grp-del", "trash", if confirm { "Click again to delete".into() } else { "Delete group".into() }, RED).on_click(cx.listener(move |this, _, _, cx| {
            if !this.groups_ui.confirm_delete {
                this.groups_ui.confirm_delete = true;
                cx.notify();
                return;
            }
            let name = this.library.group(&gid2).map(|g| g.name.clone()).unwrap_or_default();
            this.library.delete_group(&gid2);
            if this.filter_group.as_deref() == Some(gid2.as_str()) {
                clear_filter(this);
            }
            close(this);
            this.notify(format!("Deleted {name}. Its clips are still in your library"), true, cx);
        })))
        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
            this.groups_ui.menu = None;
            this.groups_ui.confirm_delete = false;
            cx.notify();
        }));
    Some(deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(drop_in(panel, "group-menu"))).with_priority(1).into_any_element())
}

/// One line per group in a menu, ticked when `all_in`, plus "New group".
/// `paths` are the clips it acts on.
fn group_lines(this: &AppView, paths: Vec<PathBuf>, place: Place, cx: &mut Context<AppView>) -> Vec<AnyElement> {
    let mut out: Vec<AnyElement> = Vec::new();
    for g in &this.library.groups {
        let all_in = !paths.is_empty() && paths.iter().all(|p| this.library.clips.iter().any(|c| &c.path == p && c.groups.contains(&g.id)));
        let (gid, paths) = (g.id.clone(), paths.clone());
        out.push(
            div()
                .id(SharedString::from(format!("grp-line-{}", g.id)))
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(36.))
                .px(px(10.))
                .rounded(px(8.))
                .text_size(px(14.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(|s| s.bg(rgb(BORDER)))
                .child(div().size(px(16.)).flex_none().flex().items_center().justify_center().child(div().size(px(10.)).rounded(px(99.)).bg(rgb(g.color))))
                .child(div().flex_1().min_w(px(0.)).truncate().child(g.name.clone()))
                .when(all_in, |d| d.child(icon("check", 15., rgb(TEXT))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if all_in {
                        let n = this.library.set_in_group(&paths, &gid, false);
                        let name = this.library.group(&gid).map(|g| g.name.clone()).unwrap_or_default();
                        if n > 0 {
                            this.notify(if n == 1 { format!("Taken out of {name}") } else { format!("{n} clips taken out of {name}") }, true, cx);
                        }
                    } else {
                        add_to(this, &paths, &gid, cx);
                    }
                    if place == Place::Select {
                        this.groups_ui.pick_open = None;
                    } else {
                        super::clips::close_menus(this);
                    }
                    cx.notify();
                }))
                .into_any_element(),
        );
    }
    // Only in the menu it was opened from (a clip's menu: that clip's).
    let naming_here = this.groups_ui.naming.as_ref().is_some_and(|n| n.id.is_none() && n.place == place && (place == Place::Select || n.clips == paths));
    if naming_here {
        out.push(div().p(px(2.)).child(name_field(this, next_color(this), cx).w_full()).into_any_element());
    } else {
        out.push(
            div()
                .id("grp-line-new")
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(36.))
                .px(px(10.))
                .rounded(px(8.))
                .text_size(px(14.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(BORDER)).text_color(rgb(TEXT)))
                .child(icon("plus", 16., rgb(MUTED)))
                .child("New group")
                .on_click(cx.listener(move |this, _, window, cx| start_naming(this, None, paths.clone(), place, window, cx)))
                .into_any_element(),
        );
    }
    out
}

/// The groups part of a clip's menu: a divider, then each group (click to
/// add the clip or take it out) and "New group".
pub fn clip_menu_lines(this: &AppView, c: &Clip, cx: &mut Context<AppView>) -> Vec<AnyElement> {
    let mut out = vec![div().h(px(1.)).mx(px(6.)).my(px(4.)).bg(rgb(BORDER)).into_any_element()];
    out.extend(group_lines(this, vec![c.path.clone()], Place::ClipMenu, cx));
    out
}

/// The select bar's "Group" button and its menu: put the picked clips in a
/// group (or take them out of one they're all in).
pub fn select_button(this: &mut AppView, bar: Bar, cx: &mut Context<AppView>) -> AnyElement {
    // Only the bar it was opened from shows the menu (both bars can be drawn at once).
    let open = this.groups_ui.pick_open == Some(bar);
    let cell = this.groups_ui.pick_btn[bar as usize].clone();
    let menu_id = if bar == Bar::Page { "sel-group" } else { "sel-group-float" };
    let btn = button(menu_id, "Group")
        .child(icon(if open { "chevron-up" } else { "chevron-down" }, 14., rgb(MUTED)))
        .on_click(cx.listener(move |this, _, _, cx| {
            if this.groups_ui.pick_open != Some(bar) && this.just_closed_menu(menu_id) {
                return;
            }
            this.groups_ui.pick_open = if this.groups_ui.pick_open.is_some() { None } else { Some(bar) };
            if this.groups_ui.pick_open.is_none() {
                this.groups_ui.naming = None;
            }
            cx.notify();
        }));
    let mut holder = div().relative().child(canvas(move |b, _, _| cell.set(Some(b)), |_, _, _, _| {}).absolute().size_full()).child(btn);
    if open {
        let picked: Vec<PathBuf> = this.picked.iter().cloned().collect();
        let lines = group_lines(this, picked, Place::Select, cx);
        let panel = div()
            .id("group-pick")
            .w(px(240.))
            .max_h(px(PICK_H))
            .overflow_y_scroll()
            .p(px(6.))
            .rounded(px(12.))
            .bg(rgb(PANEL_2))
            .border_1()
            .border_color(rgb(BORDER))
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .children(lines)
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                this.groups_ui.pick_open = None;
                this.closed_menu(menu_id);
                if this.groups_ui.naming.as_ref().is_some_and(|n| n.place == Place::Select) {
                    this.groups_ui.naming = None;
                }
                cx.notify();
            }));
        // Under the button, or over it when there isn't room below (the floating bar).
        let b = this.groups_ui.pick_btn[bar as usize].get();
        let below = b.map(|b| this.groups_ui.viewport_h - f32::from(b.origin.y + b.size.height)).unwrap_or(f32::MAX);
        let (corner, at) = match b {
            Some(b) if below < PICK_H + 24. => (gpui::Corner::BottomLeft, gpui::point(b.origin.x, b.origin.y - px(6.))),
            Some(b) => (gpui::Corner::TopLeft, gpui::point(b.origin.x, b.origin.y + b.size.height + px(6.))),
            None => (gpui::Corner::TopLeft, gpui::point(px(0.), px(0.))),
        };
        holder = holder.child(deferred(anchored().anchor(corner).position(at).snap_to_window_with_margin(px(8.)).child(drop_in(panel, "group-pick"))).with_priority(2));
    }
    holder.into_any_element()
}

/// Small dots in a clip's groups' colours, for its tile.
pub fn dots(this: &AppView, c: &Clip) -> Option<Div> {
    if c.groups.is_empty() {
        return None;
    }
    let colors: Vec<u32> = this.library.groups.iter().filter(|g| c.groups.contains(&g.id)).map(|g| g.color).take(4).collect();
    (!colors.is_empty()).then(|| div().flex_none().flex().gap(px(3.)).pl(px(6.)).children(colors.into_iter().map(|c| div().size(px(7.)).rounded(px(99.)).bg(rgb(c)))))
}

/// The grid, fading over to the picked group's clips.
pub fn grid_fade(this: &AppView, grid: AnyElement) -> AnyElement {
    match this.groups_ui.switch.as_ref().filter(|s| animating() && s.3.elapsed() < GRID_FADE_TIME) {
        Some((_, _, k, _)) => div()
            .child(grid)
            .with_animation(SharedString::from(format!("grp-grid-{k}")), Animation::new(GRID_FADE_TIME), |d, t| {
                let e = ease_out(t);
                d.opacity(0.25 + 0.75 * e).mt(px(8. * (1. - e)))
            })
            .into_any_element(),
        None => grid,
    }
}
