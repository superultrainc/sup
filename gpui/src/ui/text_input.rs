//! macOS-style text editing shared by every text field in Sup: the editing model
//! (`TextInputState`) and the element that draws it and handles the mouse (`text_field`).
//! Typed characters arrive through `input_handler`, not key events.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, ContentMask, Context, CursorStyle, DispatchPhase,
    ElementId, ElementInputHandler, Hitbox, HitboxBehavior, IntoElement, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Rgba, ScrollEvent,
    SharedString, Styled, TextAlign, TextRun, UnderlineStyle, WrappedLine, canvas, div, fill,
    point, px, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::theme::{current_theme, with_alpha};
use crate::ui::SupApp;

thread_local! {
    /// What ⌃K and friends removed, for ⌃Y (macOS keeps this apart from the clipboard).
    static KILL_BUFFER: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Which text field an event or drawing belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputId {
    Palette,
    Theme,
    Font,
    Picker,
    Comment,
    FeedbackTitle,
    FeedbackDetails,
    Help,
    TabSearch,
    Filter,
    /// The reply field of the focused review thread.
    ThreadReply,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyOutcome {
    /// Text content changed (caller should re-filter / reset list cursor).
    Changed,
    /// Only cursor or selection changed, or the key is text the system will insert.
    CursorMoved,
    /// Key was not a text-editing key (caller handles Enter, Esc, Up/Down list nav, etc.).
    NotHandled,
}

impl KeyOutcome {
    pub fn handled(self) -> bool {
        !matches!(self, Self::NotHandled)
    }
}

#[derive(Clone, Debug)]
struct EditSnapshot {
    text: String,
    cursor: usize,
    anchor: usize,
}

/// Consecutive edits of one kind undo together, as in NSTextView.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    Typing,
    Deleting,
    Other,
}

/// One visual line. `stops` are the caret positions in it: byte offset and x.
#[derive(Clone, Debug)]
struct Row {
    start: usize,
    end: usize,
    /// Ends because the text wrapped, not at a newline.
    soft: bool,
    stops: Vec<(usize, f32)>,
}

impl Row {
    fn x_of(&self, idx: usize) -> f32 {
        self.stops
            .iter()
            .rev()
            .find(|(i, _)| *i <= idx)
            .map_or(0.0, |(_, x)| *x)
    }

    fn idx_at(&self, x: f32) -> usize {
        self.stops
            .iter()
            .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs()))
            .map_or(self.start, |(i, _)| *i)
    }
}

#[derive(Clone, Debug)]
struct Drag {
    granularity: usize,
    origin: Range<usize>,
}

/// What the last paint learned, shared between the state and its element.
#[derive(Debug, Default)]
struct InputView {
    text: String,
    rows: Vec<Row>,
    inner: Bounds<Pixels>,
    line_height: f32,
    scroll_x: f32,
    scroll_y: f32,
    revealed: Option<(usize, usize, bool)>,
    drag: Option<Drag>,
}

impl InputView {
    fn position_at(&self, pos: gpui::Point<Pixels>) -> (usize, bool) {
        let y = (pos.y - self.inner.top()).as_f32() + self.scroll_y;
        let x = (pos.x - self.inner.left()).as_f32() + self.scroll_x;
        let last = self.rows.len().saturating_sub(1);
        let ix = ((y / self.line_height.max(1.0)).floor().max(0.0) as usize).min(last);
        let Some(row) = self.rows.get(ix) else {
            return (0, false);
        };
        let idx = row.idx_at(x);
        (idx, row.soft && idx == row.end)
    }

    fn bounds_of(&self, range: Range<usize>) -> Bounds<Pixels> {
        let ix = row_index(&self.rows, range.start, false);
        let (x0, x1) = self.rows.get(ix).map_or((0.0, 0.0), |r| {
            (r.x_of(range.start), r.x_of(range.end.min(r.end)))
        });
        Bounds::new(
            point(
                self.inner.left() + px(x0 - self.scroll_x),
                self.inner.top() + px(ix as f32 * self.line_height - self.scroll_y),
            ),
            size(px((x1 - x0).max(1.0)), px(self.line_height)),
        )
    }
}

fn row_index(rows: &[Row], idx: usize, upstream: bool) -> usize {
    rows.iter()
        .position(|r| idx < r.end || (idx == r.end && (!r.soft || upstream)))
        .unwrap_or(rows.len().saturating_sub(1))
}

#[derive(Clone, Debug, Default)]
pub struct TextInputState {
    pub text: String,
    /// UTF-8 byte offset of insertion caret (`0..=text.len()`, always on a char boundary).
    pub cursor: usize,
    /// UTF-8 byte offset of selection anchor (`anchor == cursor` when nothing is selected).
    pub anchor: usize,
    pub multiline: bool,
    /// Text an input method is still composing.
    pub marked: Option<Range<usize>>,
    /// At a soft wrap the caret can sit at the end of one row or the start of the next.
    upstream: bool,
    /// The x that ↑/↓ aim for, kept while passing through shorter rows.
    goal_x: Option<f32>,
    last_edit: Option<EditKind>,
    undo_stack: Vec<EditSnapshot>,
    redo_stack: Vec<EditSnapshot>,
    view: Rc<RefCell<InputView>>,
    awaiting_text: Rc<Cell<bool>>,
}

impl TextInputState {
    pub fn single_line() -> Self {
        Self::default()
    }

    pub fn multiline(initial: String) -> Self {
        Self {
            multiline: true,
            ..Self::with_text(initial)
        }
    }

    pub fn with_text(text: String) -> Self {
        let len = text.len();
        Self {
            text,
            cursor: len,
            anchor: len,
            ..Self::default()
        }
    }

    /// Rows the text takes as last drawn, for a field that grows with it.
    pub fn rows_shown(&self) -> usize {
        if self.text.is_empty() {
            return 1;
        }
        let hard = self.text.split('\n').count();
        self.view.borrow().rows.len().max(hard)
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn clear(&mut self) {
        self.set_text(String::new());
    }

    pub fn set_text(&mut self, next: String) {
        self.text = next;
        self.marked = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.move_to_end();
    }

    /// True once after a key that should reach the system as text.
    pub fn take_awaiting_text(&self) -> bool {
        self.awaiting_text.take()
    }

    fn snapshot(&self) -> EditSnapshot {
        EditSnapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        }
    }

    fn restore(&mut self, snap: EditSnapshot) {
        self.text = snap.text;
        self.marked = None;
        self.settle(snap.cursor);
        self.anchor = self.clamp_boundary(snap.anchor);
    }

    fn push_undo(&mut self, kind: EditKind) {
        self.redo_stack.clear();
        let joins = kind != EditKind::Other
            && self.last_edit == Some(kind)
            && self.selected_range().is_none();
        self.last_edit = Some(kind);
        if joins {
            return;
        }
        if self.undo_stack.len() >= 200 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(self.snapshot());
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(self.snapshot());
        self.restore(prev);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(self.snapshot());
        self.restore(next);
        true
    }

    pub fn select_all(&mut self) {
        self.settle(self.text.len());
        self.anchor = 0;
    }

    pub fn move_to_end(&mut self) {
        self.settle(self.text.len());
        self.anchor = self.cursor;
    }

    pub fn selected_range(&self) -> Option<Range<usize>> {
        let a = self.clamp_boundary(self.anchor);
        let c = self.clamp_boundary(self.cursor);
        (a != c).then(|| a.min(c)..a.max(c))
    }

    /// The selection, or an empty range at the caret.
    pub fn selection(&self) -> Range<usize> {
        self.selected_range().unwrap_or_else(|| {
            let c = self.clamp_boundary(self.cursor);
            c..c
        })
    }

    pub fn selected_text(&self) -> Option<&str> {
        self.text.get(self.selected_range()?)
    }

    fn clamp_boundary(&self, mut idx: usize) -> usize {
        idx = idx.min(self.text.len());
        while idx > 0 && !self.text.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
    }

    /// Puts the caret somewhere and ends the current undo group; the anchor is the caller's.
    fn settle(&mut self, cursor: usize) {
        self.cursor = self.clamp_boundary(cursor);
        self.upstream = false;
        self.goal_x = None;
        self.last_edit = None;
    }

    fn splice(&mut self, range: Range<usize>, with: &str, kind: EditKind) {
        self.push_undo(kind);
        self.text.replace_range(range.clone(), with);
        self.settle(range.start + with.len());
        self.anchor = self.cursor;
        self.marked = None;
        // A new line starts a new undo step.
        self.last_edit = (!with.contains('\n')).then_some(kind);
    }

    fn delete_range(&mut self, range: Range<usize>, kind: EditKind) -> KeyOutcome {
        if range.is_empty() {
            return KeyOutcome::CursorMoved;
        }
        self.splice(range, "", kind);
        KeyOutcome::Changed
    }

    /// Deletes the selection, or `range` when nothing is selected, keeping it for ⌃Y.
    fn kill(&mut self, range: Range<usize>) -> KeyOutcome {
        let range = self.selected_range().unwrap_or(range);
        if !range.is_empty() {
            KILL_BUFFER.set(self.text[range.clone()].to_string());
        }
        self.delete_range(range, EditKind::Other)
    }

    fn clean(&self, s: &str) -> String {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        let s = if self.multiline {
            s
        } else {
            s.replace('\n', " ")
        };
        // Function keys arrive as private-use characters on macOS
        s.chars()
            .filter(|c| {
                matches!(c, '\n' | '\t')
                    || !(c.is_control() || ('\u{f700}'..='\u{f8ff}').contains(c))
            })
            .collect()
    }

    /// Replaces the selection, as one undo step (paste, Return, an accepted suggestion).
    pub fn insert_str(&mut self, s: &str) -> bool {
        let clean = self.clean(s);
        let range = self.selection();
        if clean.is_empty() && range.is_empty() {
            return false;
        }
        self.splice(range, &clean, EditKind::Other);
        true
    }

    pub fn replace_range(&mut self, range: Range<usize>, with: &str) {
        self.splice(range, with, EditKind::Other);
    }

    pub fn cut_selection(&mut self) -> Option<String> {
        let range = self.selected_range()?;
        let text = self.text[range.clone()].to_string();
        self.splice(range, "", EditKind::Other);
        Some(text)
    }

    // Offsets from the system count UTF-16 units.

    pub fn to_utf16(&self, idx: usize) -> usize {
        self.text[..self.clamp_boundary(idx)].encode_utf16().count()
    }

    pub fn offset_of_utf16(&self, target: usize) -> usize {
        let mut units = 0;
        for (i, ch) in self.text.char_indices() {
            if units >= target {
                return i;
            }
            units += ch.len_utf16();
        }
        self.text.len()
    }

    pub fn range_of_utf16(&self, r: &Range<usize>) -> Range<usize> {
        let start = self.offset_of_utf16(r.start);
        start..self.offset_of_utf16(r.end).max(start)
    }

    /// Text typed on the keyboard, picked from the emoji panel, dictated or composed.
    pub fn system_insert(&mut self, range_utf16: Option<Range<usize>>, text: &str) -> bool {
        let clean = self.clean(text);
        if clean.is_empty() && !text.is_empty() {
            return false;
        }
        let composing = self.marked.clone();
        let range = range_utf16
            .map(|r| self.range_of_utf16(&r))
            .or(composing.clone())
            .unwrap_or_else(|| self.selection());
        if range.is_empty() && clean.is_empty() {
            self.marked = None;
            return composing.is_some();
        }
        if composing.is_some() {
            // The undo step was taken when composing began.
            self.text.replace_range(range.clone(), &clean);
            self.settle(range.start + clean.len());
            self.anchor = self.cursor;
            self.marked = None;
        } else {
            self.splice(range, &clean, EditKind::Typing);
        }
        true
    }

    /// Shows text an input method is still composing.
    pub fn system_mark(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        selected_utf16: Option<Range<usize>>,
    ) {
        let clean = self.clean(text);
        let range = range_utf16
            .map(|r| self.range_of_utf16(&r))
            .or(self.marked.clone())
            .unwrap_or_else(|| self.selection());
        if self.marked.is_none() {
            self.push_undo(EditKind::Other);
        }
        self.text.replace_range(range.clone(), &clean);
        let end = range.start + clean.len();
        self.marked = (!clean.is_empty()).then_some(range.start..end);
        let base = self.to_utf16(range.start);
        let sel = selected_utf16.map_or(end..end, |r| {
            self.range_of_utf16(&(base + r.start..base + r.end))
        });
        self.settle(sel.end.min(end));
        self.anchor = self.clamp_boundary(sel.start.min(end));
    }

    pub fn select_utf16(&mut self, r: &Range<usize>) {
        let r = self.range_of_utf16(r);
        self.settle(r.end);
        self.anchor = r.start;
    }

    pub fn screen_bounds(&self, range: Range<usize>) -> Bounds<Pixels> {
        self.view.borrow().bounds_of(range)
    }

    pub fn index_at(&self, pos: gpui::Point<Pixels>) -> usize {
        self.clamp_boundary(self.view.borrow().position_at(pos).0)
    }

    // Moving by character means by grapheme, so an emoji or accented letter is one step.

    fn prev_char_boundary(&self, pos: usize) -> usize {
        let pos = self.clamp_boundary(pos);
        self.text[..pos]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next_char_boundary(&self, pos: usize) -> usize {
        let pos = self.clamp_boundary(pos);
        self.text[pos..]
            .graphemes(true)
            .next()
            .map_or(self.text.len(), |g| pos + g.len())
    }

    fn prev_word_boundary(&self, pos: usize) -> usize {
        self.text
            .unicode_word_indices()
            .take_while(|(i, _)| *i < pos)
            .last()
            .map_or(0, |(i, _)| i)
    }

    fn next_word_boundary(&self, pos: usize) -> usize {
        self.text
            .unicode_word_indices()
            .map(|(i, w)| i + w.len())
            .find(|end| *end > pos)
            .unwrap_or(self.text.len())
    }

    fn paragraph_start(&self, pos: usize) -> usize {
        self.text[..self.clamp_boundary(pos)]
            .rfind('\n')
            .map_or(0, |i| i + 1)
    }

    fn paragraph_end(&self, pos: usize) -> usize {
        let pos = self.clamp_boundary(pos);
        self.text[pos..]
            .find('\n')
            .map_or(self.text.len(), |rel| pos + rel)
    }

    /// Visual rows from the last paint, or one per paragraph before the first.
    fn rows(&self) -> Vec<Row> {
        let view = self.view.borrow();
        if !view.rows.is_empty() && view.text == self.text {
            return view.rows.clone();
        }
        let mut start = 0;
        self.text
            .split('\n')
            .map(|line| {
                let mut stops: Vec<(usize, f32)> = line
                    .grapheme_indices(true)
                    .enumerate()
                    .map(|(n, (i, _))| (start + i, n as f32))
                    .collect();
                stops.push((start + line.len(), stops.len() as f32));
                let row = Row {
                    start,
                    end: start + line.len(),
                    soft: false,
                    stops,
                };
                start += line.len() + 1;
                row
            })
            .collect()
    }

    fn move_cursor(&mut self, next: usize, extend_selection: bool) -> KeyOutcome {
        self.settle(next);
        if !extend_selection {
            self.anchor = self.cursor;
        }
        self.marked = None;
        // Arrow keys at the ends still belong to the field, never to the list behind it.
        KeyOutcome::CursorMoved
    }

    fn move_vertical(&mut self, down: bool, extend_selection: bool) -> KeyOutcome {
        let rows = self.rows();
        let from = match self.selected_range() {
            Some(r) if !extend_selection => {
                if down {
                    r.end
                } else {
                    r.start
                }
            }
            _ => self.cursor,
        };
        let ix = row_index(&rows, from, self.upstream);
        // From a selection, both directions aim at the column it starts in.
        let x = self.goal_x.unwrap_or_else(|| {
            let at = if extend_selection {
                from
            } else {
                self.selection().start
            };
            rows[row_index(&rows, at, self.upstream)].x_of(at)
        });
        let target = if down {
            rows.get(ix + 1)
        } else {
            ix.checked_sub(1).and_then(|i| rows.get(i))
        };
        let (idx, upstream) = match target {
            Some(row) => {
                let idx = row.idx_at(x);
                (idx, row.soft && idx == row.end)
            }
            None if down => (self.text.len(), false),
            None => (0, false),
        };
        self.move_cursor(idx, extend_selection);
        self.goal_x = Some(x);
        self.upstream = upstream;
        KeyOutcome::CursorMoved
    }

    fn unit_at(&self, idx: usize, granularity: usize) -> Range<usize> {
        match granularity {
            0 | 1 => idx..idx,
            2 => self
                .text
                .split_word_bound_indices()
                .map(|(i, w)| i..i + w.len())
                .find(|r| idx < r.end)
                .unwrap_or_else(|| {
                    let start = self
                        .text
                        .split_word_bound_indices()
                        .next_back()
                        .map_or(0, |(i, _)| i);
                    start..self.text.len()
                }),
            _ => self.paragraph_start(idx)..self.paragraph_end(idx),
        }
    }

    pub fn mouse_down(&mut self, pos: gpui::Point<Pixels>, clicks: usize, extend: bool) {
        let (idx, upstream) = self.view.borrow().position_at(pos);
        let idx = self.clamp_boundary(idx);
        self.marked = None;
        let granularity = (clicks.max(1) - 1) % 3 + 1;
        let unit = if extend {
            let anchor = self.clamp_boundary(self.anchor);
            self.settle(idx);
            anchor..anchor
        } else {
            let unit = self.unit_at(idx, granularity);
            self.settle(unit.end);
            self.anchor = unit.start;
            unit
        };
        self.upstream = upstream && granularity == 1;
        self.view.borrow_mut().drag = Some(Drag {
            granularity,
            origin: unit,
        });
    }

    /// Extends the selection while dragging; false when no drag is under way.
    pub fn mouse_drag(&mut self, pos: gpui::Point<Pixels>) -> bool {
        let (idx, upstream, drag) = {
            let view = self.view.borrow();
            let Some(drag) = view.drag.clone() else {
                return false;
            };
            let (idx, upstream) = view.position_at(pos);
            (idx, upstream, drag)
        };
        let unit = self.unit_at(self.clamp_boundary(idx), drag.granularity);
        if unit.start < drag.origin.start {
            self.settle(unit.start);
            self.anchor = drag.origin.end;
        } else {
            self.settle(unit.end.max(drag.origin.end));
            self.anchor = drag.origin.start;
            self.upstream = upstream && drag.granularity == 1;
        }
        true
    }

    /// Handles standard macOS NSTextField / NSTextView editing, cursor movement, selection,
    /// and clipboard shortcuts. Returns `NotHandled` for non-editing keys (Enter, Esc, etc.).
    pub fn handle_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        mods: Modifiers,
        read_clipboard: impl FnOnce() -> Option<String>,
        write_clipboard: impl FnOnce(String),
    ) -> KeyOutcome {
        self.cursor = self.clamp_boundary(self.cursor);
        self.anchor = self.clamp_boundary(self.anchor);
        let cmd = mods.platform && !mods.control && !mods.alt;
        let ctrl = mods.control && !mods.platform;
        let shift = mods.shift;
        let cur = self.cursor;
        // Without shift, moving starts from the edge of the selection it moves towards.
        let sel = self.selection();
        let back = if shift { cur } else { sel.start };
        let ahead = if shift { cur } else { sel.end };
        let collapsing = !shift && !sel.is_empty();

        match key {
            "a" if cmd => {
                self.select_all();
                KeyOutcome::CursorMoved
            }
            "c" if cmd => {
                if let Some(sel) = self.selected_text() {
                    write_clipboard(sel.to_string());
                }
                KeyOutcome::CursorMoved
            }
            "x" if cmd => match self.cut_selection() {
                Some(cut) => {
                    write_clipboard(cut);
                    KeyOutcome::Changed
                }
                None => KeyOutcome::CursorMoved,
            },
            "v" if cmd => {
                if read_clipboard().is_some_and(|pasted| self.insert_str(&pasted)) {
                    KeyOutcome::Changed
                } else {
                    KeyOutcome::CursorMoved
                }
            }
            "left" if mods.platform => {
                let rows = self.rows();
                let start = rows[row_index(&rows, back, self.upstream)].start;
                self.move_cursor(start, shift)
            }
            "left" if mods.alt => self.move_cursor(self.prev_word_boundary(back), shift),
            "left" if collapsing => self.move_cursor(back, false),
            "left" => self.move_cursor(self.prev_char_boundary(back), shift),
            "right" if mods.platform => {
                let rows = self.rows();
                let row = &rows[row_index(&rows, ahead, self.upstream)];
                self.move_cursor(row.end, shift);
                self.upstream = row.soft;
                KeyOutcome::CursorMoved
            }
            "right" if mods.alt => self.move_cursor(self.next_word_boundary(ahead), shift),
            "right" if collapsing => self.move_cursor(ahead, false),
            "right" => self.move_cursor(self.next_char_boundary(ahead), shift),
            "up" if mods.platform => self.move_cursor(0, shift),
            "down" if mods.platform => self.move_cursor(self.text.len(), shift),
            "up" if self.multiline && mods.alt => {
                let start = self.paragraph_start(back);
                let target = if start == back {
                    self.paragraph_start(self.prev_char_boundary(back))
                } else {
                    start
                };
                self.move_cursor(target, shift)
            }
            "down" if self.multiline && mods.alt => {
                let end = self.paragraph_end(ahead);
                let target = if end == ahead {
                    self.paragraph_end(self.next_char_boundary(ahead))
                } else {
                    end
                };
                self.move_cursor(target, shift)
            }
            "up" if self.multiline => self.move_vertical(false, shift),
            "down" if self.multiline => self.move_vertical(true, shift),
            "p" if ctrl && self.multiline => self.move_vertical(false, shift),
            "n" if ctrl && self.multiline => self.move_vertical(true, shift),
            "home" => self.move_cursor(self.paragraph_start(back), shift),
            "end" => self.move_cursor(self.paragraph_end(ahead), shift),
            // The Emacs-style bindings every macOS text field has
            "a" if ctrl => self.move_cursor(self.paragraph_start(back), shift),
            "e" if ctrl => self.move_cursor(self.paragraph_end(ahead), shift),
            "b" if ctrl => self.move_cursor(self.prev_char_boundary(cur), shift),
            "f" if ctrl => self.move_cursor(self.next_char_boundary(cur), shift),
            "backspace" if !sel.is_empty() => self.delete_range(sel, EditKind::Other),
            "backspace" if mods.platform => {
                let rows = self.rows();
                let start = rows[row_index(&rows, cur, self.upstream)].start;
                self.delete_range(start..cur, EditKind::Other)
            }
            "backspace" if mods.alt => {
                self.delete_range(self.prev_word_boundary(cur)..cur, EditKind::Other)
            }
            "backspace" => self.delete_range(self.prev_char_boundary(cur)..cur, EditKind::Deleting),
            "h" if ctrl && !sel.is_empty() => self.delete_range(sel, EditKind::Other),
            "h" if ctrl => self.delete_range(self.prev_char_boundary(cur)..cur, EditKind::Deleting),
            "delete" if !sel.is_empty() => self.delete_range(sel, EditKind::Other),
            "delete" if mods.platform => {
                let rows = self.rows();
                let end = rows[row_index(&rows, cur, self.upstream)].end;
                self.delete_range(cur..end, EditKind::Other)
            }
            "delete" if mods.alt => {
                self.delete_range(cur..self.next_word_boundary(cur), EditKind::Other)
            }
            "delete" => self.delete_range(cur..self.next_char_boundary(cur), EditKind::Deleting),
            "d" if ctrl && !sel.is_empty() => self.delete_range(sel, EditKind::Other),
            "d" if ctrl => self.delete_range(cur..self.next_char_boundary(cur), EditKind::Deleting),
            "w" if ctrl => self.kill(self.prev_word_boundary(cur)..cur),
            "u" if ctrl => self.kill(self.paragraph_start(cur)..cur),
            "k" if ctrl => {
                let end = self.paragraph_end(cur);
                // At the end of a line ⌃K joins it with the next one.
                let end = if end == cur {
                    self.next_char_boundary(cur)
                } else {
                    end
                };
                self.kill(cur..end)
            }
            "y" if ctrl => {
                let killed = KILL_BUFFER.with_borrow(Clone::clone);
                if self.insert_str(&killed) {
                    KeyOutcome::Changed
                } else {
                    KeyOutcome::CursorMoved
                }
            }
            "t" if ctrl => {
                let mid = if cur == self.paragraph_end(cur) {
                    self.prev_char_boundary(cur)
                } else {
                    cur
                };
                let (a, b) = (self.prev_char_boundary(mid), self.next_char_boundary(mid));
                if a == mid || b == mid || !sel.is_empty() {
                    return KeyOutcome::CursorMoved;
                }
                let swapped = format!("{}{}", &self.text[mid..b], &self.text[a..mid]);
                self.splice(a..b, &swapped, EditKind::Other);
                KeyOutcome::Changed
            }
            _ => {
                let is_text = !mods.control
                    && !mods.platform
                    && key_char
                        .is_some_and(|ch| !ch.is_empty() && !ch.chars().any(|c| c.is_control()));
                if !is_text {
                    return KeyOutcome::NotHandled;
                }
                self.awaiting_text.set(true);
                KeyOutcome::CursorMoved
            }
        }
    }
}

/// Insertion caret with a 530ms 2-step blink (~1.9 wakeups/s instead of 30 FPS redraws).
/// Stops blinking when unfocused, occluded, or idle.
fn caret(id: ElementId, height_px: f32, color: Rgba) -> AnyElement {
    let bar = div()
        .w(px(CARET_W))
        .h(px(height_px))
        .rounded_full()
        .bg(color);
    match crate::power::caret_mode() {
        crate::power::CaretMode::Blink => bar
            .with_animation(
                id,
                Animation::new(Duration::from_millis(1060))
                    .repeat()
                    .with_steps(2),
                |this, delta| this.opacity(if delta < 0.5 { 1.0 } else { 0.0 }),
            )
            .into_any_element(),
        crate::power::CaretMode::Static => bar.into_any_element(),
        crate::power::CaretMode::Hidden => bar.opacity(0.0).into_any_element(),
    }
}

const CARET_W: f32 = 2.0;

/// How a field is set inside its box. Clicks in the padding count as clicks in the text.
#[derive(Clone, Copy, Default)]
pub struct FieldStyle {
    pub font_size: f32,
    pub pad_x: f32,
    pub pad_y: f32,
}

impl FieldStyle {
    pub fn size(font_size: f32) -> Self {
        Self {
            font_size,
            ..Self::default()
        }
    }

    pub fn padded(font_size: f32, pad_x: f32, pad_y: f32) -> Self {
        Self {
            font_size,
            pad_x,
            pad_y,
        }
    }
}

struct FieldPaint {
    lines: Vec<(WrappedLine, usize)>,
    selection: Vec<Bounds<Pixels>>,
    caret: Option<AnyElement>,
    hitbox: Hitbox,
    clip: Bounds<Pixels>,
    origin: gpui::Point<Pixels>,
}

/// Lays the text out in rows no wider than `wrap`, with each line's first row.
fn shape_rows(
    text: &str,
    font_size: Pixels,
    wrap: Option<Pixels>,
    run: &TextRun,
    marked: Option<&Range<usize>>,
    window: &gpui::Window,
) -> (Vec<(WrappedLine, usize)>, Vec<Row>) {
    let mut lines = Vec::new();
    let mut rows: Vec<Row> = Vec::new();
    let mut start = 0;
    for chunk in text.split('\n') {
        let first_row = rows.len();
        let end = start + chunk.len();
        let clip = |i: usize| i.clamp(start, end) - start;
        let (m0, m1) = marked.map_or((0, 0), |m| (clip(m.start), clip(m.end)));
        let part = |len, underlined: bool| TextRun {
            len,
            underline: underlined.then(|| UnderlineStyle {
                color: Some(run.color),
                thickness: px(1.0),
                wavy: false,
            }),
            ..run.clone()
        };
        let runs = [
            part(m0, false),
            part(m1 - m0, true),
            part(chunk.len() - m1, false),
        ];
        let shaped = (!chunk.is_empty())
            .then(|| {
                window
                    .text_system()
                    .shape_text(
                        SharedString::from(chunk.to_string()),
                        font_size,
                        &runs,
                        wrap,
                        None,
                    )
                    .ok()?
                    .into_iter()
                    .next()
            })
            .flatten();
        match shaped {
            None => rows.push(Row {
                start,
                end,
                soft: false,
                stops: vec![(start, 0.0)],
            }),
            Some(line) => {
                let layout = line.unwrapped_layout.clone();
                let mut breaks: Vec<usize> = line
                    .wrap_boundaries()
                    .iter()
                    .map(|b| layout.runs[b.run_ix].glyphs[b.glyph_ix].index)
                    .collect();
                breaks.push(chunk.len());
                let mut stops: Vec<usize> = chunk.grapheme_indices(true).map(|(i, _)| i).collect();
                stops.push(chunk.len());
                let mut row_start = 0;
                for (n, row_end) in breaks.iter().copied().enumerate() {
                    let x0 = layout.x_for_index(row_start);
                    rows.push(Row {
                        start: start + row_start,
                        end: start + row_end,
                        soft: n + 1 < breaks.len(),
                        stops: stops
                            .iter()
                            .filter(|i| (row_start..=row_end).contains(i))
                            .map(|i| (start + i, (layout.x_for_index(*i) - x0).as_f32()))
                            .collect(),
                    });
                    row_start = row_end;
                }
                lines.push((line, first_row));
            }
        }
        start = end + 1;
    }
    (lines, rows)
}

/// A text field's contents: text, selection, caret, scrolling and mouse selection. The caller
/// draws the box around it. Fills its parent when multiline, otherwise one line high.
pub fn text_field(
    id: InputId,
    state: &TextInputState,
    placeholder: &str,
    style: FieldStyle,
    focused: bool,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let t = current_theme();
    let multiline = state.multiline;
    let line_height = if multiline {
        (style.font_size * 1.54).round()
    } else {
        (style.font_size * 1.4).round()
    };
    let placeholder = placeholder.to_string();
    let text = state.text.clone();
    let marked = state.marked.clone();
    let selection = state.selected_range().filter(|_| focused);
    let (cursor, upstream) = (state.clamp_boundary(state.cursor), state.upstream);
    let view = state.view.clone();
    let paint_view = state.view.clone();
    let app = cx.entity();
    let paint_app = app.clone();

    let body = canvas(
        move |bounds, window, cx| {
            let inner = Bounds::new(
                bounds.origin + point(px(style.pad_x), px(style.pad_y)),
                size(
                    (bounds.size.width - px(style.pad_x * 2.0)).max(px(1.0)),
                    (bounds.size.height - px(style.pad_y * 2.0)).max(px(1.0)),
                ),
            );
            // Room for the caret after the last character, as NSTextContainer leaves
            let inner_w = inner.size.width.as_f32() - CARET_W;
            let empty = text.is_empty();
            let run = TextRun {
                len: 0,
                font: window.text_style().font(),
                color: if empty { t.faint } else { t.text_bright }.into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let (lines, rows) = shape_rows(
                if empty { &placeholder } else { &text },
                px(style.font_size),
                multiline.then_some(px(inner_w)),
                &run,
                marked.as_ref(),
                window,
            );
            let rows = if empty {
                vec![Row {
                    start: 0,
                    end: 0,
                    soft: false,
                    stops: vec![(0, 0.0)],
                }]
            } else {
                rows
            };

            let row_ix = row_index(&rows, cursor, upstream);
            let caret_x = rows[row_ix].x_of(cursor);
            let (scroll_x, scroll_y) = {
                let mut v = view.borrow_mut();
                let (w, h) = (inner_w, inner.size.height.as_f32());
                let content_w = rows
                    .iter()
                    .flat_map(|r| r.stops.last())
                    .fold(0.0_f32, |m, s| m.max(s.1));
                let content_h = rows.len() as f32 * line_height;
                // Only follow the caret when it moved, so scrolling away with the wheel sticks.
                let at = (cursor, text.len(), upstream);
                if focused && v.revealed != Some(at) {
                    v.revealed = Some(at);
                    if !multiline {
                        v.scroll_x = v.scroll_x.max(caret_x - w).min(caret_x);
                    }
                    let top = row_ix as f32 * line_height;
                    v.scroll_y = v.scroll_y.max(top + line_height - h).min(top);
                }
                if !focused {
                    v.revealed = None;
                }
                if multiline || !focused {
                    v.scroll_x = 0.0;
                }
                v.scroll_x = v.scroll_x.clamp(0.0, (content_w - w).max(0.0));
                v.scroll_y = v.scroll_y.clamp(0.0, (content_h - h).max(0.0));
                // The box around a reply was sized before these rows were known.
                if id == InputId::ThreadReply && !v.rows.is_empty() && v.rows.len() != rows.len() {
                    let app = paint_app.clone();
                    window.on_next_frame(move |_, cx| cx.notify(app.entity_id()));
                }
                v.text.clone_from(&text);
                v.rows.clone_from(&rows);
                v.inner = inner;
                v.line_height = line_height;
                (v.scroll_x, v.scroll_y)
            };
            let origin = inner.origin - point(px(scroll_x), px(scroll_y));

            let mut quads = Vec::new();
            if let Some(sel) = &selection {
                for (n, row) in rows.iter().enumerate() {
                    let from_here = sel.start < row.end || (sel.start == row.end && !row.soft);
                    if !from_here || sel.end <= row.start {
                        continue;
                    }
                    let x0 = row.x_of(sel.start.max(row.start));
                    // A selection that goes on past this row fills it to the edge.
                    let x1 = if sel.end > row.end {
                        inner_w + scroll_x
                    } else {
                        row.x_of(sel.end)
                    };
                    if x1 > x0 {
                        quads.push(Bounds::new(
                            origin + point(px(x0), px(n as f32 * line_height)),
                            size(px(x1 - x0), px(line_height)),
                        ));
                    }
                }
            }

            let clip = if multiline {
                bounds
            } else {
                Bounds::new(
                    point(inner.left() - px(1.0), bounds.top()),
                    size(inner.size.width + px(2.0), bounds.size.height),
                )
            };
            let caret_el = (focused && selection.is_none()).then(|| {
                let h = (style.font_size * 1.2).round();
                let at = origin
                    + point(
                        px(caret_x.min(inner_w + scroll_x) - 0.5),
                        px(row_ix as f32 * line_height + ((line_height - h) / 2.0).round()),
                    );
                // A new id restarts the blink, so the caret is solid while typing or moving.
                let name = format!("caret-{id:?}-{cursor}-{}-{upstream}", text.len());
                let mut el = caret(SharedString::from(name).into(), h, t.accent);
                window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                    el.prepaint_as_root(at, gpui::AvailableSpace::min_size(), window, cx);
                });
                el
            });
            FieldPaint {
                lines,
                selection: quads,
                caret: caret_el,
                hitbox: window.insert_hitbox(bounds, HitboxBehavior::Normal),
                clip,
                origin,
            }
        },
        move |bounds, mut p, window, cx| {
            window.set_cursor_style(CursorStyle::IBeam, &p.hitbox);
            if focused {
                let handle = app.read(cx).focus_handle.clone();
                let handler = ElementInputHandler::new(bounds, app.clone());
                window.handle_input(&handle, handler, cx);
            }
            let sel_bg = with_alpha(t.accent, if t.is_dark { 0.36 } else { 0.24 });
            window.with_content_mask(Some(ContentMask { bounds: p.clip }), |window| {
                for q in p.selection.drain(..) {
                    window.paint_quad(fill(q, sel_bg));
                }
                for (line, row) in &p.lines {
                    let at = p.origin + point(px(0.0), px(*row as f32 * line_height));
                    let _ = line.paint(at, px(line_height), TextAlign::Left, None, window, cx);
                }
                if let Some(caret) = p.caret.as_mut() {
                    caret.paint(window, cx);
                }
            });

            let (hitbox, handler_app) = (p.hitbox.clone(), app.clone());
            window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && ev.button == MouseButton::Left
                    && hitbox.is_hovered(window)
                {
                    handler_app.update(cx, |app, cx| app.input_mouse_down(id, ev, cx));
                    cx.stop_propagation();
                }
            });
            let (drag_view, handler_app) = (paint_view.clone(), app.clone());
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture || drag_view.borrow().drag.is_none() {
                    return;
                }
                if ev.pressed_button == Some(MouseButton::Left) {
                    handler_app.update(cx, |app, cx| app.input_mouse_drag(id, ev.position, cx));
                    cx.stop_propagation();
                } else {
                    drag_view.borrow_mut().drag = None;
                }
            });
            let up_view = paint_view.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
                if phase == DispatchPhase::Capture {
                    up_view.borrow_mut().drag = None;
                }
            });
            if multiline {
                let hitbox = p.hitbox.clone();
                window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && hitbox.should_handle_scroll(window) {
                        let dy = ev.delta.pixel_delta(px(line_height)).y.as_f32();
                        paint_view.borrow_mut().scroll_y -= dy;
                        cx.notify(app.entity_id());
                        cx.stop_propagation();
                    }
                });
            }
        },
    )
    .size_full();

    if multiline {
        div().size_full().child(body).into_any_element()
    } else {
        div()
            .flex_1()
            .min_w_0()
            .h(px(line_height + style.pad_y * 2.0))
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods() -> Modifiers {
        Modifiers::default()
    }
    fn cmd() -> Modifiers {
        Modifiers {
            platform: true,
            ..Default::default()
        }
    }
    fn opt() -> Modifiers {
        Modifiers {
            alt: true,
            ..Default::default()
        }
    }
    fn shift() -> Modifiers {
        Modifiers {
            shift: true,
            ..Default::default()
        }
    }

    /// Parses `one |two` (caret) or `one [two]` (selection), with ⏎ for newlines.
    fn parse(marked: &str) -> TextInputState {
        let mut s = TextInputState::multiline(String::new());
        let (mut cursor, mut anchor) = (0, None);
        for ch in marked.chars() {
            match ch {
                '|' | ']' => cursor = s.text.len(),
                '[' => anchor = Some(s.text.len()),
                '⏎' => s.text.push('\n'),
                c => s.text.push(c),
            }
        }
        s.cursor = cursor;
        s.anchor = anchor.unwrap_or(cursor);
        s
    }

    fn show(s: &TextInputState) -> String {
        let r = s.selection();
        let (a, m, z) = (&s.text[..r.start], &s.text[r.clone()], &s.text[r.end..]);
        let out = if m.is_empty() {
            format!("{a}|{z}")
        } else {
            format!("{a}[{m}]{z}")
        };
        out.replace('\n', "⏎")
    }

    /// Gives the state the rows a paint would, wrapped after the space nearest `cols`.
    fn wrap(s: &TextInputState, cols: usize) {
        let mut rows = Vec::new();
        let mut start = 0;
        while s.text.len() - start > cols {
            let end = s.text[..start + cols].rfind(' ').unwrap() + 1;
            rows.push((start, end, true));
            start = end;
        }
        rows.push((start, s.text.len(), false));
        let mut view = s.view.borrow_mut();
        view.text = s.text.clone();
        view.rows = rows
            .into_iter()
            .map(|(start, end, soft)| Row {
                start,
                end,
                soft,
                stops: (start..=end).map(|i| (i, (i - start) as f32)).collect(),
            })
            .collect();
    }

    #[test]
    fn keys_do_what_appkit_does() {
        let mut failures = Vec::new();
        let table = include_str!("appkit_text.tsv");
        for line in table.lines().filter(|l| !l.starts_with('#')) {
            let [keys, before, after] = line.split('\t').collect::<Vec<_>>()[..] else {
                panic!("bad row: {line}");
            };
            let mut s = parse(before);
            let wrapped = keys.strip_prefix("wrap ");
            if wrapped.is_some() {
                wrap(&s, 10);
                // Where the recording's caret started when set exactly on a wrap
                s.upstream = true;
            }
            for key in wrapped.unwrap_or(keys).split(' ') {
                let (key, times) = key
                    .split_once('*')
                    .map_or((key, 1), |(k, n)| (k, n.parse().unwrap()));
                let (m, name) = key.rsplit_once('-').unwrap_or(("", key));
                let m = Modifiers {
                    alt: m == "alt",
                    platform: m == "cmd",
                    control: m == "ctrl",
                    ..Default::default()
                };
                for _ in 0..times {
                    s.handle_key(name, None, m, || None, |_| {});
                    if wrapped.is_some() {
                        wrap(&s, 10);
                    }
                }
            }
            if show(&s) != after {
                failures.push(format!("{line}\n   got {}", show(&s)));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn double_click_picks_the_unit_appkit_picks() {
        for (text, at, want) in [
            ("one\ntwo", 3, "\n"),
            ("one two", 1, "one"),
            ("one two", 3, " "),
            ("foo-bar x", 1, "foo"),
            ("foo_bar", 1, "foo_bar"),
            ("don't", 1, "don't"),
            ("a, b", 1, ","),
            ("one", 3, "one"),
        ] {
            let s = TextInputState::multiline(text.into());
            assert_eq!(&text[s.unit_at(at, 2)], want, "{text:?} at {at}");
        }
    }

    #[test]
    fn typing_undoes_as_one_step_until_the_caret_moves() {
        let mut s = TextInputState::multiline(String::new());
        for ch in ["h", "e", "y"] {
            s.system_insert(None, ch);
        }
        s.handle_key("left", None, mods(), || None, |_| {});
        s.system_insert(None, "!");
        assert_eq!(s.text, "he!y");
        assert!(s.undo());
        assert_eq!(s.text, "hey");
        assert!(s.undo());
        assert_eq!(s.text, "");
        assert!(s.redo() && s.redo());
        assert_eq!(s.text, "he!y");
    }

    #[test]
    fn composed_text_replaces_what_was_being_composed() {
        let mut s = TextInputState::with_text("caf".into());
        // Option-E then E
        s.system_mark(None, "´", Some(0..1));
        assert_eq!((s.text.as_str(), s.marked.clone()), ("caf´", Some(3..5)));
        s.system_insert(None, "é");
        assert_eq!(
            (s.text.as_str(), s.marked.clone(), s.cursor),
            ("café", None, 5)
        );
        // Offsets are UTF-16: the emoji is two units and four bytes
        s.system_insert(None, "😀");
        s.system_insert(Some(4..6), "x");
        assert_eq!(s.text, "caféx");
        s.undo();
        s.undo();
        assert_eq!(s.text, "caf");
    }

    #[test]
    fn typed_keys_wait_for_the_system_but_controls_do_not() {
        let mut s = TextInputState::single_line();
        s.handle_key("a", Some("a"), mods(), || None, |_| {});
        assert_eq!(s.text, "");
        assert!(s.take_awaiting_text() && !s.take_awaiting_text());
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        assert_eq!(
            s.handle_key("q", Some("q"), ctrl, || None, |_| {}),
            KeyOutcome::NotHandled
        );
        // Function keys come as private-use characters
        assert!(!s.system_insert(None, "\u{f704}"));
        assert_eq!(s.text, "");
    }

    #[test]
    fn killed_text_comes_back_with_yank() {
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        let mut s = parse("one |two");
        s.handle_key("k", None, ctrl, || None, |_| {});
        s.handle_key("a", None, ctrl, || None, |_| {});
        s.handle_key("y", None, ctrl, || None, |_| {});
        assert_eq!(show(&s), "two|one ");
    }

    #[test]
    fn macos_cursor_nav_selection_and_deletion() {
        let mut s = TextInputState::with_text("hello world".into());
        assert_eq!(s.cursor, 11);

        // Option+Left jumps to start of "world"
        s.handle_key("left", None, opt(), || None, |_| {});
        assert_eq!(s.cursor, 6);

        // Type inserts in-place at cursor
        s.system_insert(None, "big ");
        assert_eq!(s.text, "hello big world");
        assert_eq!(s.cursor, 10);

        // Shift+Option+Left selects "big "
        let mut sh_opt = opt();
        sh_opt.shift = true;
        s.handle_key("left", None, sh_opt, || None, |_| {});
        assert_eq!(s.selected_text(), Some("big "));

        // Typing replaces active selection
        s.system_insert(None, "new ");
        assert_eq!(s.text, "hello new world");

        // Cmd+A selects all, Cmd+C copies, Backspace clears
        let mut copied = String::new();
        s.handle_key("a", Some("a"), cmd(), || None, |_| {});
        assert_eq!(s.selected_text(), Some("hello new world"));
        s.handle_key("c", Some("c"), cmd(), || None, |v| copied = v);
        assert_eq!(copied, "hello new world");
        s.handle_key("backspace", None, mods(), || None, |_| {});
        assert_eq!(s.text, "");
        assert_eq!(s.cursor, 0);

        // Paste inserts & strips newlines in single-line mode
        s.handle_key("v", Some("v"), cmd(), || Some("foo\nbar".into()), |_| {});
        assert_eq!(s.text, "foo bar");

        // Cmd+Left moves to start, forward delete removes 'f', Option+Delete removes "oo"
        s.handle_key("left", None, cmd(), || None, |_| {});
        assert_eq!(s.cursor, 0);
        s.handle_key("delete", None, mods(), || None, |_| {});
        assert_eq!(s.text, "oo bar");
        s.handle_key("delete", None, opt(), || None, |_| {});
        assert_eq!(s.text, " bar");

        // Shift+End selects rest, Cut removes & copies
        let mut cut = String::new();
        s.handle_key("end", None, shift(), || None, |_| {});
        s.handle_key("x", Some("x"), cmd(), || None, |v| cut = v);
        assert_eq!(cut, " bar");
        assert_eq!(s.text, "");
    }

    #[test]
    fn macos_cmd_backspace_and_multiline_vertical_nav() {
        let mut s = TextInputState::multiline("first line\nsecond line".into());
        // Up moves to first line preserving column
        s.handle_key("up", None, mods(), || None, |_| {});
        assert_eq!(s.cursor, 10); // end of "first line"
        // Cmd+Backspace deletes to line start, Undo restores it, Redo re-applies it
        s.handle_key("backspace", None, cmd(), || None, |_| {});
        assert_eq!(s.text, "\nsecond line");
        assert_eq!(s.cursor, 0);
        assert!(s.undo());
        assert_eq!(s.text, "first line\nsecond line");
        assert_eq!(s.cursor, 10);
        assert!(s.redo());
        assert_eq!(s.text, "\nsecond line");
        assert_eq!(s.cursor, 0);
    }
}
