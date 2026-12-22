//! Single-line text input, adapted from GPUI's `examples/input.rs`
//! (Zed Industries, Apache-2.0) and restyled for Poro (copied from Neo).

use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::{
    actions, div, fill, point, prelude::*, px, relative, size, App, Bounds, ClipboardItem, ContentMask, Context,
    CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    GlobalElementId, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    Pixels, Point, ShapedLine, SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window,
};
use unicode_segmentation::*;

use crate::ui::theme::{rgb, rgba, ACCENT, MUTED, TEXT};

/// How long the cursor stays on, then off.
const BLINK: Duration = Duration::from_millis(530);

actions!(
    text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        ShowCharacterPalette,
        Paste,
        Cut,
        Copy,
        Submit,
    ]
);

pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    /// Where the text starts (moved left by `scroll_x`), for mouse clicks.
    last_bounds: Option<Bounds<Pixels>>,
    /// How far the text is moved left so the cursor stays in a box too
    /// narrow for all of it.
    scroll_x: Pixels,
    is_selecting: bool,
    /// While selecting with the mouse: where it is across the box, and
    /// whether the text is scrolling because it's past an edge.
    drag_x: Option<Pixels>,
    autoscrolling: bool,
    /// The box's left and right edges on screen, as last drawn.
    box_edges: Option<(Pixels, Pixels)>,
    /// When the cursor last moved (it shows solid, then blinks from there).
    blink_from: Instant,
    /// Redraws the cursor at each blink while the box has focus.
    blink_task: Option<gpui::Task<()>>,
    /// Show dots instead of the text (passphrases); also disables copy/cut.
    masked: bool,
    select_on_focus: bool,
}

pub struct Submitted;

const MASK: char = '•';

impl EventEmitter<Submitted> for TextInput {}

/// The text was edited (typed, pasted, deleted).
pub struct Changed;

impl EventEmitter<Changed> for TextInput {}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("TextInput")),
        KeyBinding::new("delete", Delete, Some("TextInput")),
        KeyBinding::new("left", Left, Some("TextInput")),
        KeyBinding::new("right", Right, Some("TextInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("TextInput")),
        KeyBinding::new("shift-right", SelectRight, Some("TextInput")),
        KeyBinding::new("ctrl-a", SelectAll, Some("TextInput")),
        KeyBinding::new("ctrl-v", Paste, Some("TextInput")),
        KeyBinding::new("ctrl-c", Copy, Some("TextInput")),
        KeyBinding::new("ctrl-x", Cut, Some("TextInput")),
        KeyBinding::new("home", Home, Some("TextInput")),
        KeyBinding::new("end", End, Some("TextInput")),
        KeyBinding::new("enter", Submit, Some("TextInput")),
    ]);
}

impl TextInput {
    pub fn new(cx: &mut Context<Self>, placeholder: &str, content: &str) -> Self {
        TextInput {
            focus_handle: cx.focus_handle(),
            content: content.to_string().into(),
            placeholder: placeholder.to_string().into(),
            selected_range: content.len()..content.len(),
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            scroll_x: px(0.),
            is_selecting: false,
            drag_x: None,
            autoscrolling: false,
            box_edges: None,
            masked: false,
            select_on_focus: false,
            blink_from: Instant::now(),
            blink_task: None,
        }
    }

    /// The first click into the box picks all of its text (so typing replaces it).
    pub fn select_on_focus(mut self) -> Self {
        self.select_on_focus = true;
        self
    }

    #[allow(dead_code)]
    /// A passphrase field: shows dots, can't be copied from.
    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.set_text("", cx);
    }

    /// What's drawn: the text, or one dot per character when masked.
    fn display_text(&self) -> SharedString {
        if self.masked {
            MASK.to_string().repeat(self.content.chars().count()).into()
        } else {
            self.content.clone()
        }
    }

    /// Content byte offset -> drawn-text byte offset.
    fn to_display(&self, offset: usize) -> usize {
        if self.masked {
            self.content[..offset.min(self.content.len())].chars().count() * MASK.len_utf8()
        } else {
            offset
        }
    }

    /// Drawn-text byte offset -> content byte offset.
    fn from_display(&self, offset: usize) -> usize {
        if self.masked {
            let n = offset / MASK.len_utf8();
            self.content.char_indices().nth(n).map(|(i, _)| i).unwrap_or(self.content.len())
        } else {
            offset
        }
    }

    /// Selects all the text (so typing replaces it).
    pub fn select_everything(&mut self, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        cx.notify();
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.content = text.to_string().into();
        self.selected_range = text.len()..text.len();
        self.marked_range = None;
        cx.notify();
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(Submitted);
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx)
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), cx);
        } else {
            self.move_to(self.selected_range.end, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx)
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Double-click (or the first click, when asked): pick all of it.
        if event.click_count >= 2 || (self.select_on_focus && !self.focus_handle.is_focused(window)) {
            self.select_everything(cx);
            return;
        }
        self.is_selecting = true;

        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
        self.drag_x = None;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            // Past an edge (beside the box, not above or below it), the
            // scrolling moves the selection instead of the mouse.
            let beside = self.last_bounds.is_some_and(|b| event.position.y >= b.top() - px(12.) && event.position.y <= b.bottom() + px(12.));
            self.drag_x = beside.then_some(event.position.x);
            if beside && self.past_edge() != px(0.) {
                if !self.autoscrolling {
                    self.start_autoscroll(cx);
                }
            } else {
                self.select_to(self.index_for_mouse_position(event.position), cx);
            }
        }
    }

    /// How far the mouse is past the box's left edge (negative) or right
    /// edge (positive) while selecting; zero inside it.
    fn past_edge(&self) -> Pixels {
        let (Some(x), Some((left, right))) = (self.drag_x, self.box_edges) else { return px(0.) };
        if x < left {
            x - left
        } else if x > right {
            x - right
        } else {
            px(0.)
        }
    }

    /// Selecting with the mouse held past an edge: the text keeps
    /// scrolling that way (faster the further out the mouse is) and the
    /// selection grows with it, until the mouse comes back, the button is
    /// let go, or the text's start or end is reached.
    fn start_autoscroll(&mut self, cx: &mut Context<Self>) {
        self.autoscrolling = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
            let go = this.update(cx, |this, cx| this.autoscroll_step(cx)).unwrap_or(false);
            if !go {
                break;
            }
        })
        .detach();
    }

    /// One step of `start_autoscroll`. Returns false when it's done.
    fn autoscroll_step(&mut self, cx: &mut Context<Self>) -> bool {
        let past = self.past_edge();
        let (Some((left, right)), Some(line)) = (self.box_edges, self.last_layout.as_ref()) else {
            self.autoscrolling = false;
            return false;
        };
        if !self.is_selecting || past == px(0.) {
            self.autoscrolling = false;
            return false;
        }
        // About a character a step just past the edge, up to 30 px far out.
        let step = (f32::from(past).abs() / 4.).clamp(1.5, 30.);
        let width = right - left - px(2.);
        let max = (line.width - width).max(px(0.));
        let forward = past > px(0.);
        let scroll = if forward { (self.scroll_x + px(step)).min(max) } else { (self.scroll_x - px(step)).max(px(0.)) };
        // The selection ends at the edge the mouse is past.
        let index = self.from_display(line.closest_index_for_x(if forward { scroll + width } else { scroll }));
        self.scroll_x = scroll;
        self.select_to(index, cx);
        let done = if forward { index >= self.content.len() } else { index == 0 };
        if done {
            self.autoscrolling = false;
        }
        !done
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_text_in_range(None, &text.replace("\n", " "), window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.blink_from = Instant::now();
        cx.notify()
    }

    /// The cursor is on in this half of the blink (always right after it moves).
    fn cursor_visible(&self) -> bool {
        (self.blink_from.elapsed().as_millis() / BLINK.as_millis()) % 2 == 0
    }

    /// Starts blinking (the box just got focus), or stops (it lost it).
    fn update_blink(&mut self, focused: bool, cx: &mut Context<Self>) {
        if !focused {
            self.blink_task = None;
            return;
        }
        if self.blink_task.is_some() {
            return;
        }
        self.blink_from = Instant::now();
        self.blink_task = Some(cx.spawn(async move |this, cx| loop {
            // Wake at the next on/off switch, measured from the last cursor move.
            let wait = match this.read_with(cx, |t, _| BLINK - Duration::from_millis((t.blink_from.elapsed().as_millis() % BLINK.as_millis()) as u64)) {
                Ok(w) => w,
                Err(_) => break,
            };
            cx.background_executor().timer(wait).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }));
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }

        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.content.len();
        }
        self.from_display(line.closest_index_for_x(position.x - bounds.left()))
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.blink_from = Instant::now();
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        cx.notify()
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;

        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }

        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        within(&self.content, range_utf16)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }

}

/// A range Windows counted in UTF-16, in `text`'s own bytes: always inside it,
/// and never backwards.
pub(crate) fn within(text: &str, range: &Range<usize>) -> Range<usize> {
    let at = |utf16: usize| {
        let mut n = 0;
        for (i, c) in text.char_indices() {
            if n >= utf16 {
                return i;
            }
            n += c.len_utf16();
        }
        text.len()
    };
    let (a, b) = (at(range.start), at(range.end));
    a.min(b)..a.max(b)
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.marked_range.take();
        self.blink_from = Instant::now();
        cx.emit(Changed);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        self.selected_range = new_selected_range_utf16
            .as_ref()
            // (Counted in the new text, which now starts at `range.start`.)
            .map(|new_range| within(new_text, new_range))
            .map(|new_range| new_range.start + range.start..new_range.end + range.start)
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());

        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let last_layout = self.last_layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(
                bounds.left() + last_layout.x_for_index(self.to_display(range.start)),
                bounds.top(),
            ),
            point(
                bounds.left() + last_layout.x_for_index(self.to_display(range.end)),
                bounds.bottom(),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;

        let utf8_index = self.from_display(last_layout.index_for_x(point.x - line_point.x)?);
        Some(self.offset_to_utf16(utf8_index))
    }
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    /// The text's bounds, moved left by the scroll.
    text_bounds: Bounds<Pixels>,
    scroll_x: Pixels,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.display_text();
        let selected_range = input.to_display(input.selected_range.start)..input.to_display(input.selected_range.end);
        let cursor = input.to_display(input.cursor_offset());
        let style = window.text_style();

        let (display_text, text_color) = if content.is_empty() {
            (input.placeholder.clone(), rgb(MUTED).into())
        } else {
            (content, style.color)
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let marked = input.marked_range.as_ref().filter(|_| !input.content.is_empty()).map(|r| input.to_display(r.start)..input.to_display(r.end));
        let runs = if let Some(marked_range) = marked.as_ref() {
            vec![
                TextRun {
                    len: marked_range.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked_range.end - marked_range.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len() - marked_range.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else {
            vec![run]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);

        let cursor_pos = line.x_for_index(cursor);
        // Text wider than the box: move it left just enough to show the
        // cursor, and no further than its end.
        let width = bounds.size.width - px(2.);
        let mut scroll_x = input.scroll_x;
        if input.content.is_empty() || line.width <= width {
            scroll_x = px(0.);
        } else {
            if cursor_pos - scroll_x > width {
                scroll_x = cursor_pos - width;
            }
            if cursor_pos < scroll_x {
                scroll_x = cursor_pos;
            }
            scroll_x = scroll_x.min(line.width - width).max(px(0.));
        }
        let bounds = Bounds::new(point(bounds.left() - scroll_x, bounds.top()), size(bounds.size.width + scroll_x, bounds.size.height));
        let (selection, cursor) = if selected_range.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + cursor_pos, bounds.top()),
                        size(px(2.), bounds.bottom() - bounds.top()),
                    ),
                    rgb(TEXT),
                )),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() + line.x_for_index(selected_range.start),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() + line.x_for_index(selected_range.end),
                            bounds.bottom(),
                        ),
                    ),
                    rgba(ACCENT << 8 | 0x55),
                )),
                None,
            )
        };
        PrepaintState {
            line: Some(line),
            text_bounds: bounds,
            scroll_x,
            cursor,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        let text_bounds = prepaint.text_bounds;
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(text_bounds, self.input.clone()),
            cx,
        );
        let Some(line) = prepaint.line.take() else { return };
        // Only inside the box (and the cursor's width past its right edge).
        let mask = Bounds::new(bounds.origin, size(bounds.size.width + px(2.), bounds.size.height));
        let visible = focus_handle.is_focused(window) && self.input.read(cx).cursor_visible();
        window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
            if let Some(selection) = prepaint.selection.take() {
                window.paint_quad(selection)
            }
            line.paint(text_bounds.origin, window.line_height(), window, cx).ok();
            if visible {
                if let Some(cursor) = prepaint.cursor.take() {
                    window.paint_quad(cursor);
                }
            }
        });

        let scroll_x = prepaint.scroll_x;
        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(line);
            input.last_bounds = Some(text_bounds);
            input.box_edges = Some((bounds.left(), bounds.right()));
            input.scroll_x = scroll_x;
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        self.update_blink(focused, cx);
        div()
            .flex()
            // Fill the box, so a click or drag anywhere on the text lands here.
            .w_full()
            .key_context("TextInput")
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_action(cx.listener(Self::submit))
            .line_height(px(20.))
            .text_size(px(14.))
            .text_color(rgb(TEXT))
            .child(
                // The surrounding search field draws the box and focus ring.
                div()
                    .h(px(20. + 7. * 2.))
                    .w_full()
                    .px(px(2.))
                    .py(px(7.))
                    .child(TextElement { input: cx.entity() }),
            )
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::within;

    #[test]
    fn ranges_from_windows() {
        // 日本 (3 bytes, 1 unit each), 😀 (4 bytes, 2 units).
        let t = "a日本😀b";
        assert_eq!(within(t, &(1..3)), 1..7);
        assert_eq!(within(t, &(3..5)), 7..11);
        // Halfway through a character, past the end, backwards.
        assert_eq!(within(t, &(4..99)), 11..12);
        assert_eq!(within(t, &(3..1)), 1..7);
        assert_eq!(within("", &(5..2)), 0..0);
        for a in 0..9 {
            for b in 0..9 {
                let _ = &t[within(t, &(a..b))];
            }
        }
    }
}
