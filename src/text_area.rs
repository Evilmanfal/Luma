//! A text box of several lines: it wraps, Enter starts a new line, and it
//! grows with what's in it. A smaller cousin of `text_input.rs`, whose keys
//! and looks it shares.

use std::ops::Range;

use gpui::{
    actions, div, fill, point, prelude::*, px, relative, size, App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, Focusable, GlobalElementId, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Style, TextAlign, TextRun,
    UTF16Selection, Window, WrappedLine,
};
use unicode_segmentation::*;

use crate::text_input::{Backspace, Copy, Cut, Delete, End, Home, Left, Paste, Right, SelectAll, SelectLeft, SelectRight};
use crate::ui::theme::{rgb, rgba, ACCENT, MUTED, TEXT};

actions!(text_area, [NewLine, Up, Down, SelectUp, SelectDown]);

const LINE: Pixels = px(20.);
/// The most it takes, in bytes.
const MOST: usize = 4000;

pub fn bind_keys(cx: &mut App) {
    let at = Some("TextArea");
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, at),
        KeyBinding::new("delete", Delete, at),
        KeyBinding::new("left", Left, at),
        KeyBinding::new("right", Right, at),
        KeyBinding::new("up", Up, at),
        KeyBinding::new("down", Down, at),
        KeyBinding::new("shift-left", SelectLeft, at),
        KeyBinding::new("shift-right", SelectRight, at),
        KeyBinding::new("shift-up", SelectUp, at),
        KeyBinding::new("shift-down", SelectDown, at),
        KeyBinding::new("ctrl-a", SelectAll, at),
        KeyBinding::new("ctrl-v", Paste, at),
        KeyBinding::new("ctrl-c", Copy, at),
        KeyBinding::new("ctrl-x", Cut, at),
        KeyBinding::new("home", Home, at),
        KeyBinding::new("end", End, at),
        KeyBinding::new("enter", NewLine, at),
        KeyBinding::new("shift-enter", NewLine, at),
    ]);
}

pub struct TextArea {
    focus: FocusHandle,
    text: String,
    placeholder: SharedString,
    /// What's selected (nothing: where the cursor is), and whether the
    /// cursor is at its start.
    selected: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    /// As last drawn: each line with where it starts in the text, and where.
    lines: Vec<(usize, WrappedLine)>,
    bounds: Option<Bounds<Pixels>>,
    selecting: bool,
}

impl TextArea {
    pub fn new(cx: &mut Context<Self>, placeholder: &str) -> Self {
        TextArea {
            focus: cx.focus_handle(),
            text: String::new(),
            placeholder: placeholder.to_string().into(),
            selected: 0..0,
            reversed: false,
            marked: None,
            lines: Vec::new(),
            bounds: None,
            selecting: false,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.text.clear();
        self.lines.clear();
        self.marked = None;
        self.move_to(0, cx);
    }

    fn cursor(&self) -> usize {
        if self.reversed { self.selected.start } else { self.selected.end }
    }

    fn move_to(&mut self, at: usize, cx: &mut Context<Self>) {
        self.selected = at..at;
        self.reversed = false;
        cx.notify();
    }

    fn select_to(&mut self, at: usize, cx: &mut Context<Self>) {
        let anchor = if self.reversed { self.selected.end } else { self.selected.start };
        self.reversed = at < anchor;
        self.selected = at.min(anchor)..at.max(anchor);
        cx.notify();
    }

    fn before(&self, at: usize) -> usize {
        self.text[..at].grapheme_indices(true).next_back().map_or(0, |(i, _)| i)
    }

    fn after(&self, at: usize) -> usize {
        self.text[at..].graphemes(true).next().map_or(at, |g| at + g.len())
    }

    /// Where byte `at` is drawn, from the text's top left.
    fn place(&self, at: usize) -> Point<Pixels> {
        let mut top = px(0.);
        for (i, (start, line)) in self.lines.iter().enumerate() {
            if at <= start + line.len() || i + 1 == self.lines.len() {
                let p = line.position_for_index(at.saturating_sub(*start).min(line.len()), LINE).unwrap_or_default();
                return point(p.x, p.y + top);
            }
            top += line.size(LINE).height;
        }
        point(px(0.), px(0.))
    }

    /// The byte drawn nearest to `p` (from the text's top left).
    fn nearest(&self, p: Point<Pixels>) -> usize {
        if p.y < px(0.) {
            return 0;
        }
        let mut top = px(0.);
        for (start, line) in &self.lines {
            let h = line.size(LINE).height;
            if p.y < top + h {
                let at = line.closest_index_for_position(point(p.x.max(px(0.)), p.y - top), LINE).unwrap_or_else(|i| i);
                return (start + at).min(self.text.len());
            }
            top += h;
        }
        self.text.len()
    }

    fn line_away(&self, down: bool) -> usize {
        let p = self.place(self.cursor());
        self.nearest(point(p.x, p.y + if down { LINE * 1.5 } else { LINE * -0.5 }))
    }

    /// The start or end of the cursor's line, as drawn.
    fn line_edge(&self, end: bool) -> usize {
        let p = self.place(self.cursor());
        self.nearest(point(if end { px(100_000.) } else { px(0.) }, p.y + LINE * 0.5))
    }

    fn replace(&mut self, range: Range<usize>, new: &str, cx: &mut Context<Self>) {
        let new = new.replace("\r\n", "\n").replace('\r', "\n");
        let room = MOST.saturating_sub(self.text.len() - range.len());
        let mut fits = new.len().min(room);
        while !new.is_char_boundary(fits) {
            fits -= 1;
        }
        self.text.replace_range(range.clone(), &new[..fits]);
        self.marked = None;
        self.move_to(range.start + fits, cx);
    }

    fn from_mouse(&self, p: Point<Pixels>) -> usize {
        self.bounds.map_or(0, |b| self.nearest(p - b.origin))
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.from_mouse(e.position);
        self.selecting = true;
        if e.click_count == 2 {
            // The word under the mouse.
            let word = self.text.split_word_bound_indices().find(|(i, w)| at >= *i && at < i + w.len()).map(|(i, w)| i..i + w.len());
            self.selected = word.unwrap_or(at..at);
            self.reversed = false;
            self.selecting = false;
            cx.notify();
        } else if e.modifiers.shift {
            self.select_to(at, cx);
        } else {
            self.move_to(at, cx);
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting && e.pressed_button == Some(MouseButton::Left) {
            self.select_to(self.from_mouse(e.position), cx);
        }
    }

    fn copy(&self, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text[self.selected.clone()].to_string()));
        }
    }

    /// Windows counts text in UTF-16.
    fn to_utf8(&self, at: usize) -> usize {
        let mut n = 0;
        for (i, c) in self.text.char_indices() {
            if n >= at {
                return i;
            }
            n += c.len_utf16();
        }
        self.text.len()
    }

    fn to_utf16(&self, at: usize) -> usize {
        self.text[..at.min(self.text.len())].encode_utf16().count()
    }
}

impl EntityInputHandler for TextArea {
    fn text_for_range(&mut self, range: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let r = self.to_utf8(range.start)..self.to_utf8(range.end);
        actual.replace(self.to_utf16(r.start)..self.to_utf16(r.end));
        Some(self.text[r].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.to_utf16(self.selected.start)..self.to_utf16(self.selected.end), reversed: self.reversed })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.to_utf16(r.start)..self.to_utf16(r.end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, new: &str, _: &mut Window, cx: &mut Context<Self>) {
        let r = range.map(|r| self.to_utf8(r.start)..self.to_utf8(r.end)).or(self.marked.clone()).unwrap_or(self.selected.clone());
        self.replace(r, new, cx);
    }

    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, new: &str, _: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        let r = range.map(|r| self.to_utf8(r.start)..self.to_utf8(r.end)).or(self.marked.clone()).unwrap_or(self.selected.clone());
        let start = r.start;
        self.replace(r, new, cx);
        self.marked = (self.cursor() > start).then(|| start..self.cursor());
    }

    fn bounds_for_range(&mut self, range: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let p = self.place(self.to_utf8(range.start));
        Some(Bounds::new(bounds.origin + p, size(px(1.), LINE)))
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.to_utf16(self.from_mouse(p)))
    }
}

/// The text, drawn.
struct Lines {
    area: Entity<TextArea>,
}

impl Lines {
    fn shape(text: SharedString, color: gpui::Hsla, width: Option<Pixels>, window: &mut Window) -> Vec<(usize, WrappedLine)> {
        let style = window.text_style();
        let run = TextRun { len: text.len(), font: style.font(), color, background_color: None, underline: None, strikethrough: None };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let shaped = window.text_system().shape_text(text, font_size, &[run], width, None).unwrap_or_default();
        let mut start = 0;
        shaped
            .into_iter()
            .map(|l| {
                let at = start;
                start += l.len() + 1;
                (at, l)
            })
            .collect()
    }
}

impl IntoElement for Lines {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Lines {
    type RequestLayoutState = ();
    type PrepaintState = Vec<(usize, WrappedLine)>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let text: SharedString = self.area.read(cx).text.clone().into();
        let id = window.request_measured_layout(style, move |known, space, window, _| {
            let width = known.width.or(match space.width {
                gpui::AvailableSpace::Definite(w) => Some(w),
                _ => None,
            });
            let h = Lines::shape(text.clone(), rgb(TEXT).into(), width, window).iter().fold(px(0.), |h, (_, l)| h + l.size(LINE).height);
            size(width.unwrap_or(px(200.)), h.max(LINE))
        });
        (id, ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Self::PrepaintState {
        let area = self.area.read(cx);
        let empty = area.text.is_empty();
        let (text, color) = if empty { (area.placeholder.clone(), rgb(MUTED).into()) } else { (area.text.clone().into(), rgb(TEXT).into()) };
        let lines = Lines::shape(text, color, Some(bounds.size.width), window);
        self.area.update(cx, |a, _| {
            a.lines = if empty { Vec::new() } else { lines.clone() };
            a.bounds = Some(bounds);
        });
        lines
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), lines: &mut Self::PrepaintState, window: &mut Window, cx: &mut App) {
        let focus = self.area.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.area.clone()), cx);
        let area = self.area.read(cx);
        let selected = area.selected.clone();
        if !selected.is_empty() {
            let (a, b) = (area.place(selected.start), area.place(selected.end));
            let mut y = a.y;
            while y <= b.y {
                let left = if y == a.y { a.x } else { px(0.) };
                let right = if y == b.y { b.x } else { bounds.size.width };
                window.paint_quad(fill(Bounds::from_corners(bounds.origin + point(left, y), bounds.origin + point(right, y + LINE)), rgba(ACCENT << 8 | 0x55)));
                y += LINE;
            }
        }
        let cursor = (selected.is_empty() && focus.is_focused(window)).then(|| area.place(area.cursor()));
        let mut top = bounds.origin;
        for (_, l) in lines.iter() {
            let _ = l.paint(top, LINE, TextAlign::Left, None, window, cx);
            top.y += l.size(LINE).height;
        }
        if let Some(p) = cursor {
            window.paint_quad(fill(Bounds::new(bounds.origin + p, size(px(2.), LINE)), rgb(TEXT)));
        }
    }
}

impl Render for TextArea {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .h_full()
            .key_context("TextArea")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(|t, _: &NewLine, _, cx| t.replace(t.selected.clone(), "\n", cx)))
            .on_action(cx.listener(|t, _: &Backspace, _, cx| {
                let r = if t.selected.is_empty() { t.before(t.cursor())..t.cursor() } else { t.selected.clone() };
                t.replace(r, "", cx)
            }))
            .on_action(cx.listener(|t, _: &Delete, _, cx| {
                let r = if t.selected.is_empty() { t.cursor()..t.after(t.cursor()) } else { t.selected.clone() };
                t.replace(r, "", cx)
            }))
            .on_action(cx.listener(|t, _: &Left, _, cx| t.move_to(if t.selected.is_empty() { t.before(t.cursor()) } else { t.selected.start }, cx)))
            .on_action(cx.listener(|t, _: &Right, _, cx| t.move_to(if t.selected.is_empty() { t.after(t.cursor()) } else { t.selected.end }, cx)))
            .on_action(cx.listener(|t, _: &Up, _, cx| t.move_to(t.line_away(false), cx)))
            .on_action(cx.listener(|t, _: &Down, _, cx| t.move_to(t.line_away(true), cx)))
            .on_action(cx.listener(|t, _: &SelectLeft, _, cx| t.select_to(t.before(t.cursor()), cx)))
            .on_action(cx.listener(|t, _: &SelectRight, _, cx| t.select_to(t.after(t.cursor()), cx)))
            .on_action(cx.listener(|t, _: &SelectUp, _, cx| t.select_to(t.line_away(false), cx)))
            .on_action(cx.listener(|t, _: &SelectDown, _, cx| t.select_to(t.line_away(true), cx)))
            .on_action(cx.listener(|t, _: &Home, _, cx| t.move_to(t.line_edge(false), cx)))
            .on_action(cx.listener(|t, _: &End, _, cx| t.move_to(t.line_edge(true), cx)))
            .on_action(cx.listener(|t, _: &SelectAll, _, cx| {
                t.selected = 0..t.text.len();
                t.reversed = false;
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &Copy, _, cx| t.copy(cx)))
            .on_action(cx.listener(|t, _: &Cut, _, cx| {
                t.copy(cx);
                t.replace(t.selected.clone(), "", cx);
            }))
            .on_action(cx.listener(|t, _: &Paste, _, cx| {
                if let Some(s) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    t.replace(t.selected.clone(), &s, cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .text_size(px(14.))
            .line_height(LINE)
            .text_color(rgb(TEXT))
            .child(Lines { area: cx.entity() })
    }
}

impl Focusable for TextArea {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
