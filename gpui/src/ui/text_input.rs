//! Native macOS-style text input state and flush caret/selection renderer shared across all
//! Sup text inputs (top-bar Search, Shortcuts filter, Command Palette, Theme Picker,
//! Reviewer Picker, PR tab search, and multiline Comment composer).

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, IntoElement, Modifiers, ParentElement, Pixels, Rgba,
    Styled, div, px,
};

use crate::theme::{current_theme, with_alpha};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyOutcome {
    /// Text content changed (caller should re-filter / reset list cursor).
    Changed,
    /// Only cursor or selection changed (caller should repaint, no re-filter needed).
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

#[derive(Clone, Debug, Default)]
pub struct TextInputState {
    pub text: String,
    /// UTF-8 byte offset of insertion caret (`0..=text.len()`, always on a char boundary).
    pub cursor: usize,
    /// UTF-8 byte offset of selection anchor (`anchor == cursor` when nothing is selected).
    pub anchor: usize,
    pub multiline: bool,
    undo_stack: Vec<EditSnapshot>,
    redo_stack: Vec<EditSnapshot>,
}

impl TextInputState {
    pub fn single_line() -> Self {
        Self::default()
    }

    pub fn multiline(initial: String) -> Self {
        let len = initial.len();
        Self {
            text: initial,
            cursor: len,
            anchor: len,
            multiline: true,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn with_text(text: String) -> Self {
        let len = text.len();
        Self {
            text,
            cursor: len,
            anchor: len,
            multiline: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.anchor = 0;
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    pub fn set_text(&mut self, next: String) {
        let len = next.len();
        self.text = next;
        self.cursor = len;
        self.anchor = len;
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    fn push_undo(&mut self) {
        if self.undo_stack.len() >= 64 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(EditSnapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(EditSnapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        self.text = prev.text;
        self.cursor = self.clamp_boundary(prev.cursor);
        self.anchor = self.clamp_boundary(prev.anchor);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(EditSnapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        self.text = next.text;
        self.cursor = self.clamp_boundary(next.cursor);
        self.anchor = self.clamp_boundary(next.anchor);
        true
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.text.len();
    }

    pub fn move_to_end(&mut self) {
        let len = self.text.len();
        self.cursor = len;
        self.anchor = len;
    }

    pub fn selected_range(&self) -> Option<std::ops::Range<usize>> {
        let a = self.clamp_boundary(self.anchor);
        let c = self.clamp_boundary(self.cursor);
        if a == c {
            None
        } else {
            Some(a.min(c)..a.max(c))
        }
    }

    pub fn selected_text(&self) -> Option<&str> {
        let range = self.selected_range()?;
        self.text.get(range)
    }

    fn clamp_boundary(&self, mut idx: usize) -> usize {
        idx = idx.min(self.text.len());
        while idx > 0 && !self.text.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
    }

    fn delete_selection_raw(&mut self) -> bool {
        let Some(range) = self.selected_range() else {
            return false;
        };
        self.text.replace_range(range.clone(), "");
        self.cursor = range.start;
        self.anchor = range.start;
        true
    }

    fn delete_selection(&mut self) -> bool {
        if self.selected_range().is_none() {
            return false;
        }
        self.push_undo();
        self.delete_selection_raw()
    }

    pub fn insert_str(&mut self, s: &str) -> bool {
        let clean: String = if self.multiline {
            s.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            s.replace(['\r', '\n'], " ")
        };
        if clean.is_empty() {
            return self.delete_selection();
        }
        self.push_undo();
        self.delete_selection_raw();
        let pos = self.clamp_boundary(self.cursor);
        self.text.insert_str(pos, &clean);
        self.cursor = pos + clean.len();
        self.anchor = self.cursor;
        true
    }

    pub fn cut_selection(&mut self) -> Option<String> {
        let text = self.selected_text()?.to_string();
        self.delete_selection();
        Some(text)
    }

    fn prev_char_boundary(&self, pos: usize) -> usize {
        let pos = self.clamp_boundary(pos);
        self.text[..pos]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    fn next_char_boundary(&self, pos: usize) -> usize {
        let pos = self.clamp_boundary(pos);
        let Some(ch) = self.text[pos..].chars().next() else {
            return self.text.len();
        };
        pos + ch.len_utf8()
    }

    fn prev_word_boundary(&self, pos: usize) -> usize {
        let mut p = self.clamp_boundary(pos);
        // If immediately after a newline in multiline, step over just the newline
        if self.multiline && p > 0 && self.text.as_bytes()[p - 1] == b'\n' {
            return p - 1;
        }
        // Skip horizontal whitespace/punctuation backward, then word chars backward (macOS Option+Left)
        while p > 0 {
            let prev = self.prev_char_boundary(p);
            let ch = self.text[prev..p].chars().next().unwrap();
            if ch == '\n' {
                return p;
            }
            if is_word_char(ch) {
                break;
            }
            p = prev;
        }
        while p > 0 {
            let prev = self.prev_char_boundary(p);
            let ch = self.text[prev..p].chars().next().unwrap();
            if !is_word_char(ch) {
                break;
            }
            p = prev;
        }
        p
    }

    fn next_word_boundary(&self, pos: usize) -> usize {
        let mut p = self.clamp_boundary(pos);
        let len = self.text.len();
        if self.multiline && p < len && self.text.as_bytes()[p] == b'\n' {
            return p + 1;
        }
        while p < len {
            let next = self.next_char_boundary(p);
            let ch = self.text[p..next].chars().next().unwrap();
            if ch == '\n' {
                return p;
            }
            if is_word_char(ch) {
                break;
            }
            p = next;
        }
        while p < len {
            let next = self.next_char_boundary(p);
            let ch = self.text[p..next].chars().next().unwrap();
            if !is_word_char(ch) {
                break;
            }
            p = next;
        }
        p
    }

    fn line_start(&self, pos: usize) -> usize {
        let pos = self.clamp_boundary(pos);
        if !self.multiline {
            return 0;
        }
        self.text[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0)
    }

    fn line_end(&self, pos: usize) -> usize {
        let pos = self.clamp_boundary(pos);
        if !self.multiline {
            return self.text.len();
        }
        self.text[pos..]
            .find('\n')
            .map(|rel| pos + rel)
            .unwrap_or(self.text.len())
    }

    fn move_cursor(&mut self, next: usize, extend_selection: bool) -> KeyOutcome {
        let next = self.clamp_boundary(next);
        let old = (self.cursor, self.anchor);
        self.cursor = next;
        if !extend_selection {
            self.anchor = next;
        }
        if (self.cursor, self.anchor) != old {
            KeyOutcome::CursorMoved
        } else {
            // Still consume arrow keys inside text inputs so they don't leak to list navigation
            KeyOutcome::CursorMoved
        }
    }

    fn move_vertical(&mut self, dir: isize, extend_selection: bool) -> KeyOutcome {
        let cur = self.clamp_boundary(self.cursor);
        let ls = self.line_start(cur);
        let col = self.text[ls..cur].chars().count();
        let target = if dir < 0 {
            if ls == 0 {
                0
            } else {
                let prev_end = ls - 1;
                let prev_start = self.line_start(prev_end);
                byte_at_char_col(&self.text[prev_start..prev_end], col) + prev_start
            }
        } else {
            let le = self.line_end(cur);
            if le >= self.text.len() {
                self.text.len()
            } else {
                let next_start = le + 1;
                let next_end = self.line_end(next_start);
                byte_at_char_col(&self.text[next_start..next_end], col) + next_start
            }
        };
        self.move_cursor(target, extend_selection)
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

        match key {
            // Select All (⌘A)
            "a" if mods.platform && !mods.control && !mods.alt => {
                self.select_all();
                return KeyOutcome::CursorMoved;
            }
            // Copy (⌘C)
            "c" if mods.platform && !mods.control && !mods.alt => {
                if let Some(sel) = self.selected_text() {
                    write_clipboard(sel.to_string());
                }
                return KeyOutcome::CursorMoved;
            }
            // Cut (⌘X)
            "x" if mods.platform && !mods.control && !mods.alt => {
                if let Some(cut) = self.cut_selection() {
                    write_clipboard(cut);
                    return KeyOutcome::Changed;
                }
                return KeyOutcome::CursorMoved;
            }
            // Paste (⌘V)
            "v" if mods.platform && !mods.control && !mods.alt => {
                if let Some(pasted) = read_clipboard()
                    && self.insert_str(&pasted)
                {
                    return KeyOutcome::Changed;
                }
                return KeyOutcome::CursorMoved;
            }
            // Left navigation (←, ⌥←, ⌘←, Shift+...)
            "left" => {
                if !mods.shift && !mods.platform && !mods.alt
                    && let Some(range) = self.selected_range()
                {
                    return self.move_cursor(range.start, false);
                }
                let next = if mods.platform {
                    self.line_start(self.cursor)
                } else if mods.alt {
                    self.prev_word_boundary(self.cursor)
                } else {
                    self.prev_char_boundary(self.cursor)
                };
                return self.move_cursor(next, mods.shift);
            }
            // Right navigation (→, ⌥→, ⌘→, Shift+...)
            "right" => {
                if !mods.shift && !mods.platform && !mods.alt
                    && let Some(range) = self.selected_range()
                {
                    return self.move_cursor(range.end, false);
                }
                let next = if mods.platform {
                    self.line_end(self.cursor)
                } else if mods.alt {
                    self.next_word_boundary(self.cursor)
                } else {
                    self.next_char_boundary(self.cursor)
                };
                return self.move_cursor(next, mods.shift);
            }
            "up" if self.multiline || mods.platform => {
                if mods.platform {
                    return self.move_cursor(0, mods.shift);
                }
                return self.move_vertical(-1, mods.shift);
            }
            "down" if self.multiline || mods.platform => {
                if mods.platform {
                    return self.move_cursor(self.text.len(), mods.shift);
                }
                return self.move_vertical(1, mods.shift);
            }
            "home" => {
                let target = if mods.platform {
                    0
                } else {
                    self.line_start(self.cursor)
                };
                return self.move_cursor(target, mods.shift);
            }
            "end" => {
                let target = if mods.platform {
                    self.text.len()
                } else {
                    self.line_end(self.cursor)
                };
                return self.move_cursor(target, mods.shift);
            }
            // macOS Emacs-style cursor bindings (standard in every NSTextField / NSTextView)
            "a" if mods.control && !mods.platform => {
                let target = self.line_start(self.cursor);
                return self.move_cursor(target, mods.shift);
            }
            "e" if mods.control && !mods.platform => {
                let target = self.line_end(self.cursor);
                return self.move_cursor(target, mods.shift);
            }
            "b" if mods.control && !mods.platform => {
                let target = self.prev_char_boundary(self.cursor);
                return self.move_cursor(target, mods.shift);
            }
            "f" if mods.control && !mods.platform => {
                let target = self.next_char_boundary(self.cursor);
                return self.move_cursor(target, mods.shift);
            }
            // Backspace (plain, ⌥+Backspace word, ⌘+Backspace to line start)
            "backspace" => {
                if self.delete_selection() {
                    return KeyOutcome::Changed;
                }
                if self.cursor == 0 {
                    return KeyOutcome::CursorMoved;
                }
                let start = if mods.platform {
                    let ls = self.line_start(self.cursor);
                    if ls == self.cursor && self.multiline && self.cursor > 0 {
                        self.cursor - 1
                    } else {
                        ls
                    }
                } else if mods.alt {
                    self.prev_word_boundary(self.cursor)
                } else {
                    self.prev_char_boundary(self.cursor)
                };
                if start < self.cursor {
                    self.push_undo();
                    self.text.replace_range(start..self.cursor, "");
                    self.cursor = start;
                    self.anchor = start;
                    return KeyOutcome::Changed;
                }
                return KeyOutcome::CursorMoved;
            }
            // Forward delete (fn+Backspace / Delete / Ctrl+D)
            "delete" => {
                if self.delete_selection() {
                    return KeyOutcome::Changed;
                }
                if self.cursor >= self.text.len() {
                    return KeyOutcome::CursorMoved;
                }
                let end = if mods.alt {
                    self.next_word_boundary(self.cursor)
                } else {
                    self.next_char_boundary(self.cursor)
                };
                if end > self.cursor {
                    self.push_undo();
                    self.text.replace_range(self.cursor..end, "");
                    self.anchor = self.cursor;
                    return KeyOutcome::Changed;
                }
                return KeyOutcome::CursorMoved;
            }
            "d" if mods.control && !mods.platform => {
                if self.delete_selection() {
                    return KeyOutcome::Changed;
                }
                if self.cursor < self.text.len() {
                    let end = self.next_char_boundary(self.cursor);
                    self.push_undo();
                    self.text.replace_range(self.cursor..end, "");
                    self.anchor = self.cursor;
                    return KeyOutcome::Changed;
                }
                return KeyOutcome::CursorMoved;
            }
            "w" if mods.control && !mods.platform => {
                if self.delete_selection() {
                    return KeyOutcome::Changed;
                }
                let start = self.prev_word_boundary(self.cursor);
                if start < self.cursor {
                    self.push_undo();
                    self.text.replace_range(start..self.cursor, "");
                    self.cursor = start;
                    self.anchor = start;
                    return KeyOutcome::Changed;
                }
                return KeyOutcome::CursorMoved;
            }
            "u" if mods.control && !mods.platform => {
                if self.delete_selection() {
                    return KeyOutcome::Changed;
                }
                let ls = self.line_start(self.cursor);
                if ls < self.cursor {
                    self.push_undo();
                    self.text.replace_range(ls..self.cursor, "");
                    self.cursor = ls;
                    self.anchor = ls;
                    return KeyOutcome::Changed;
                }
                return KeyOutcome::CursorMoved;
            }
            "k" if mods.control && !mods.platform => {
                if self.delete_selection() {
                    return KeyOutcome::Changed;
                }
                let le = self.line_end(self.cursor);
                if le > self.cursor {
                    self.push_undo();
                    self.text.replace_range(self.cursor..le, "");
                    self.anchor = self.cursor;
                    return KeyOutcome::Changed;
                }
                return KeyOutcome::CursorMoved;
            }
            _ => {}
        }

        // Printable text insertion (supports macOS Option-key characters too!)
        if !mods.control
            && !mods.platform
            && let Some(ch) = key_char
            && !ch.is_empty()
            && !ch.chars().any(|c| c.is_control())
        {
            if self.insert_str(ch) {
                return KeyOutcome::Changed;
            }
        }

        KeyOutcome::NotHandled
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn byte_at_char_col(line: &str, target_col: usize) -> usize {
    line.char_indices()
        .nth(target_col)
        .map(|(i, _)| i)
        .unwrap_or(line.len())
}

/// Renders a crisp 1.5px macOS insertion caret with smooth idle blink (disabled in screenshots).
pub fn macos_caret(id: &'static str, height_px: f32, color: Rgba) -> AnyElement {
    let animate = !crate::theme::is_screenshot_mode();
    let bar = div()
        .w(px(1.5))
        .h(px(height_px))
        .flex_none()
        .rounded_full()
        .bg(color);
    if animate {
        bar.with_animation(
            id,
            Animation::new(Duration::from_millis(1060))
                .repeat()
                .with_max_fps(30.0),
            |this, delta| {
                // Crisp macOS NSTextField step-like smooth pulse (mostly solid, gentle dip)
                let phase = (delta * std::f32::consts::TAU).cos() * 0.5 + 0.5;
                let a = if phase > 0.35 { 1.0 } else { 0.12 + 0.88 * (phase / 0.35) };
                this.opacity(a)
            },
        )
        .into_any_element()
    } else {
        bar.into_any_element()
    }
}

/// Zero-layout-width flush caret anchor so moving the cursor left/right inside text
/// never shifts adjacent characters horizontally and keeps 0px spacing right against the text.
fn flush_caret(id: &'static str, height_px: f32, color: Rgba, at_start: bool) -> AnyElement {
    div()
        .relative()
        .w(px(0.0))
        .h(px(height_px))
        .flex_none()
        .child(
            div()
                .absolute()
                .left(if at_start { px(0.0) } else { px(-0.5) })
                .top_0()
                .child(macos_caret(id, height_px, color)),
        )
        .into_any_element()
}

/// Renders a single-line macOS text input body with:
/// - **0px flush caret** right against the start of the placeholder when empty (no awkward gap!)
/// - **0px flush caret** directly touching the character before/after the cursor with zero text shift
/// - **Native selection highlight** (`⌘A`, `Shift+←/→`) with caret hidden while text is selected
pub fn render_single_line_input(
    state: &TextInputState,
    caret_id: &'static str,
    placeholder: &str,
    font_size: Pixels,
    caret_height: f32,
    text_color: Rgba,
    placeholder_color: Rgba,
    caret_color: Rgba,
) -> AnyElement {
    let t = current_theme();
    let sel_bg = with_alpha(t.accent, if t.is_dark { 0.36 } else { 0.24 });

    if state.is_empty() {
        return div()
            .relative()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .child(macos_caret(caret_id, caret_height, caret_color)),
            )
            .child(
                div()
                    .pl(px(1.5))
                    .text_size(font_size)
                    .text_color(placeholder_color)
                    .child(placeholder.to_string()),
            )
            .into_any_element();
    }

    let mut row = div()
        .flex_1()
        .min_w_0()
        .pr(px(2.0))
        .flex()
        .flex_row()
        .items_center()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_size(font_size)
        .text_color(text_color);

    if let Some(range) = state.selected_range() {
        let before = &state.text[..range.start];
        let sel = &state.text[range.clone()];
        let after = &state.text[range.end..];
        if !before.is_empty() {
            row = row.child(div().flex_none().child(before.to_string()));
        }
        row = row.child(
            div()
                .flex_none()
                .rounded(px(2.5))
                .bg(sel_bg)
                .text_color(t.text_bright)
                .child(sel.to_string()),
        );
        if !after.is_empty() {
            row = row.child(div().flex_none().child(after.to_string()));
        }
    } else {
        let c = state.clamp_boundary(state.cursor);
        let before = &state.text[..c];
        let after = &state.text[c..];
        if !before.is_empty() {
            row = row.child(div().flex_none().child(before.to_string()));
        }
        row = row.child(flush_caret(caret_id, caret_height, caret_color, c == 0));
        if !after.is_empty() {
            row = row.child(div().flex_none().child(after.to_string()));
        }
    }

    row.into_any_element()
}

/// Renders a multiline macOS text composer body (e.g. PR comment modal) with flush inline caret
/// and per-line selection highlight (replacing the old Unicode `▏` glyph).
pub fn render_multiline_input(
    state: &TextInputState,
    caret_id: &'static str,
    placeholder: &str,
    font_size: Pixels,
    line_height: Pixels,
    caret_height: f32,
    text_color: Rgba,
    placeholder_color: Rgba,
    caret_color: Rgba,
) -> AnyElement {
    let t = current_theme();
    let sel_bg = with_alpha(t.accent, if t.is_dark { 0.36 } else { 0.24 });

    if state.is_empty() {
        return div()
            .relative()
            .w_full()
            .flex()
            .items_center()
            .line_height(line_height)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(2.0))
                    .child(macos_caret(caret_id, caret_height, caret_color)),
            )
            .child(
                div()
                    .pl(px(1.5))
                    .text_size(font_size)
                    .line_height(line_height)
                    .text_color(placeholder_color)
                    .child(placeholder.to_string()),
            )
            .into_any_element();
    }

    let sel_range = state.selected_range();
    let cursor = state.clamp_boundary(state.cursor);
    let mut col = div().w_full().flex().flex_col();

    let mut offset = 0usize;
    for raw_line in state.text.split('\n') {
        let line_start = offset;
        let line_end = offset + raw_line.len();
        offset = line_end + 1;

        let mut line_row = div()
            .w_full()
            .min_h(line_height)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .text_size(font_size)
            .line_height(line_height)
            .text_color(text_color);

        if let Some(ref sr) = sel_range {
            if sr.end <= line_start || sr.start >= line_end {
                line_row = line_row.child(raw_line.to_string());
            } else {
                let s0 = sr.start.saturating_sub(line_start).min(raw_line.len());
                let s1 = sr.end.saturating_sub(line_start).min(raw_line.len());
                if s0 > 0 {
                    line_row = line_row.child(raw_line[..s0].to_string());
                }
                if s1 > s0 {
                    line_row = line_row.child(
                        div()
                            .rounded(px(2.0))
                            .bg(sel_bg)
                            .text_color(t.text_bright)
                            .child(raw_line[s0..s1].to_string()),
                    );
                }
                if s1 < raw_line.len() {
                    line_row = line_row.child(raw_line[s1..].to_string());
                }
            }
        } else if cursor >= line_start && cursor <= line_end {
            let rel = cursor - line_start;
            let before = &raw_line[..rel];
            let after = &raw_line[rel..];
            if !before.is_empty() {
                line_row = line_row.child(before.to_string());
            }
            line_row = line_row.child(flush_caret(caret_id, caret_height, caret_color, rel == 0));
            if !after.is_empty() {
                line_row = line_row.child(after.to_string());
            }
        } else {
            line_row = line_row.child(raw_line.to_string());
        }

        col = col.child(line_row);
    }

    col.into_any_element()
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

    #[test]
    fn macos_cursor_nav_selection_and_deletion() {
        let mut s = TextInputState::with_text("hello world".into());
        assert_eq!(s.cursor, 11);

        // Option+Left jumps to start of "world"
        s.handle_key("left", None, opt(), || None, |_| {});
        assert_eq!(s.cursor, 6);

        // Type inserts in-place at cursor
        s.handle_key("a", Some("big "), mods(), || None, |_| {});
        assert_eq!(s.text, "hello big world");
        assert_eq!(s.cursor, 10);

        // Shift+Option+Left selects "big "
        let mut sh_opt = opt();
        sh_opt.shift = true;
        s.handle_key("left", None, sh_opt, || None, |_| {});
        assert_eq!(s.selected_text(), Some("big "));

        // Typing replaces active selection
        s.handle_key("x", Some("new "), mods(), || None, |_| {});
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
