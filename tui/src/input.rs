//! Routes keys and the mouse, and composes the screen.

use crate::ansi::ellipsis;
use crate::app::{App, Confirm, Dialog, plural};
use crate::detail::Tab;
use crate::list::FIRST_ROW;
use crate::style::bold;
use crate::term::{Key, Mouse, MouseKind};
use crate::theme::theme;
use crate::{sys, ui};

const WHEEL_STEP: usize = 3;

impl App {
    pub fn handle_key(&mut self, key: Key) {
        let name = key.name.as_str();
        if name == "ctrl+c" {
            self.quitting = true;
        } else if self.palette.is_some() {
            self.handle_palette_key(key);
        } else if let Some(d) = &self.dialog {
            match d {
                Dialog::Feedback(_) => self.handle_feedback_key(key),
                Dialog::Update => self.handle_update_key(&key),
                Dialog::SignIn(_) => self.handle_sign_in_key(&key),
            }
        } else if self.merge.is_some() {
            self.handle_merge_key(key);
        } else if self.comment.is_some() {
            self.handle_comment_key(key);
        } else if self.confirm.is_some() {
            self.handle_confirm_key(&key);
        } else if name == "ctrl+k" && !self.typing() {
            self.open_palette();
        } else if self.help {
            match name {
                "?" | "esc" | "q" => self.help = false,
                "j" | "down" => self.scroll_help(1),
                "k" | "up" => self.scroll_help(-1),
                "ctrl+d" | " " | "pgdown" => self.scroll_help(10),
                "ctrl+u" | "pgup" => self.scroll_help(-10),
                _ => {}
            }
        } else if self.gallery.is_some() {
            self.handle_gallery_key(key);
        } else if self.detail.as_ref().is_some_and(|v| v.picker.is_some()) {
            self.handle_picker_key(key);
        } else if self.detail.is_some() {
            self.handle_detail_key(key);
        } else if self.filter_mode {
            self.handle_filter_key(key);
        } else {
            self.handle_list_key(key);
        }
    }

    fn handle_confirm_key(&mut self, key: &Key) {
        match key.name.as_str() {
            "y" | "Y" | "enter" => {
                let Some((action, pr)) = self.confirm.take() else {
                    return;
                };
                match action {
                    Confirm::Approve => self.submit_review("approve", pr, String::new()),
                    Confirm::Close => self.close_pr(pr),
                    Confirm::Draft => self.set_draft(pr, true),
                    Confirm::Ready => self.set_draft(pr, false),
                    Confirm::Workflows(ids) => self.approve_workflows(pr, ids),
                }
            }
            "n" | "N" | "esc" | "q" => self.confirm = None,
            _ => {}
        }
    }

    fn handle_filter_key(&mut self, key: Key) {
        let text = &mut self.filter.filter_text;
        match key.name.as_str() {
            "esc" => {
                self.filter_mode = false;
                text.clear();
            }
            "enter" => {
                self.filter_mode = false;
                return;
            }
            // cmd+backspace in most macOS terminals.
            "ctrl+u" => text.clear(),
            "backspace" | "ctrl+h" | "delete" => {
                text.pop();
            }
            _ => match key.line_text() {
                Some(t) => text.push_str(&t),
                None => return,
            },
        }
        // Editing away a typed status name lifts the filter it set.
        if self.filter.status_filter_index.is_some() {
            self.filter.status_filter_index = None;
        }
        self.apply_filter();
    }

    fn handle_list_key(&mut self, key: Key) {
        // These keep the last action's result on screen.
        match key.name.as_str() {
            "s" | "S" => {
                self.filter
                    .cycle_status(if key.name == "s" { 1 } else { -1 });
                return self.apply_filter();
            }
            "p" | "P" => {
                self.filter.cycle_repo(if key.name == "p" { 1 } else { -1 });
                return self.apply_filter();
            }
            _ => {}
        }
        self.status.clear();
        let last = self.filtered.len().saturating_sub(1);
        match key.name.as_str() {
            "q" => self.quitting = true,
            // Clears filters first; quits only when there are none.
            "esc" => {
                if self.filter.is_active() {
                    self.filter.clear_all();
                    self.apply_filter();
                } else {
                    self.quitting = true;
                }
            }
            "up" | "k" => self.move_cursor(self.cursor.saturating_sub(1)),
            "down" | "j" => self.move_cursor((self.cursor + 1).min(last)),
            "g" | "home" => self.move_cursor(0),
            "G" | "end" => self.move_cursor(last),
            "a" => {
                self.filter.toggle_my_prs(&self.current_user);
                self.apply_filter();
            }
            "r" => {
                self.filter.toggle_my_reviews(&self.current_user);
                self.apply_filter();
            }
            "R" if self.signed_out => self.open_sign_in(),
            "R" => {
                if self.err.take().is_some() {
                    self.loading = true;
                }
                self.start_refresh();
            }
            // Typing a filter would swallow the preview's shortcuts.
            "/" if !self.preview_active() => {
                self.filter_mode = true;
                self.filter.filter_text.clear();
                self.apply_filter();
            }
            "?" => self.open_help(),
            " " => {
                self.preview_on = !self.preview_on;
                if self.preview_on && self.width < 100 {
                    self.status = "The preview needs 100 columns".into();
                }
                self.schedule_prefetch();
            }
            "ctrl+d" | "ctrl+u" if self.preview_active() => {
                let height = self.height;
                if let Some(v) = &mut self.preview {
                    let half = v.body_height(height) / 2;
                    let p = v.pane();
                    p.scroll = if key.name == "ctrl+d" {
                        p.scroll + half
                    } else {
                        p.scroll.saturating_sub(half)
                    };
                }
            }
            "enter" | "v" => {
                if let Some(pr) = self.current_pr().cloned() {
                    self.open_detail(pr);
                }
            }
            "d" => {
                if let Some(pr) = self.current_pr().cloned() {
                    self.open_detail(pr);
                    self.set_tab(Tab::Files);
                }
            }
            "O" => {
                for pr in &self.filtered {
                    if let Err(e) = sys::open_url(&pr.url()) {
                        self.status = e;
                        break;
                    }
                }
            }
            _ => self.handle_action_key(&key),
        }
    }

    fn move_cursor(&mut self, to: usize) {
        self.cursor = to;
        self.schedule_prefetch();
    }

    /// Keys that act on the current PR, from the list or its view.
    pub fn handle_action_key(&mut self, key: &Key) {
        let Some(pr) = self.current_pr().cloned() else {
            return;
        };
        self.status.clear();
        match key.name.as_str() {
            "m" => self.open_merge(pr),
            "A" => self.confirm = Some((Confirm::Approve, pr)),
            "X" => self.confirm = Some((Confirm::Close, pr)),
            "W" if pr.is_draft => self.confirm = Some((Confirm::Ready, pr)),
            "W" => self.confirm = Some((Confirm::Draft, pr)),
            "D" => self.open_comment("request-changes", pr),
            "M" => self.open_comment("comment", pr),
            "o" => self.status = sys::open_url(&pr.url()).err().unwrap_or_default(),
            "c" => {
                self.status = match sys::copy(&pr.url()) {
                    Ok(()) => format!("✓ Copied PR #{} link", pr.number),
                    Err(e) => e,
                };
            }
            _ => {}
        }
    }

    pub fn handle_mouse(&mut self, m: Mouse) {
        if self.help && self.palette.is_none() {
            match m.kind {
                MouseKind::WheelUp => self.scroll_help(-(WHEEL_STEP as isize)),
                MouseKind::WheelDown => self.scroll_help(WHEEL_STEP as isize),
                MouseKind::LeftPress => {}
            }
            return;
        }
        let modal = self.palette.is_some()
            || self.dialog.is_some()
            || self.confirm.is_some()
            || self.merge.is_some()
            || self.comment.is_some()
            || self.gallery.is_some();
        if modal {
            return;
        }
        let height = self.height;
        if let Some(v) = &mut self.detail {
            if v.picker.is_some() {
                return;
            }
            let top = v.header_height();
            match m.kind {
                MouseKind::WheelUp => {
                    let p = v.pane();
                    p.scroll = p.scroll.saturating_sub(WHEEL_STEP);
                }
                MouseKind::WheelDown => v.pane().scroll += WHEEL_STEP,
                MouseKind::LeftPress if m.y + 2 == top => {
                    if let Some(t) = v.tab_at(m.x) {
                        self.set_tab(t);
                    }
                }
                MouseKind::LeftPress => {
                    if v.tab == Tab::Files && m.x < v.tree_width() && m.y >= top {
                        v.click_tree(m.y - top, height);
                    }
                }
            }
            return;
        }
        if self.filter_mode {
            return;
        }
        if self.preview_active() && m.x > self.preview_list_width() {
            let Some(v) = &mut self.preview else { return };
            let p = v.pane();
            match m.kind {
                MouseKind::WheelUp => p.scroll = p.scroll.saturating_sub(WHEEL_STEP),
                MouseKind::WheelDown => p.scroll += WHEEL_STEP,
                MouseKind::LeftPress => {
                    let pr = v.pr.clone();
                    self.open_detail(pr);
                }
            }
            return;
        }
        let last = self.filtered.len().saturating_sub(1);
        match m.kind {
            MouseKind::WheelUp => self.move_cursor(self.cursor.saturating_sub(1)),
            MouseKind::WheelDown => self.move_cursor((self.cursor + 1).min(last)),
            MouseKind::LeftPress => {
                let Some(row) = m.y.checked_sub(FIRST_ROW) else {
                    return;
                };
                let i = self.list_start() + row;
                // Rows below the last visible PR belong to the footer.
                if i >= self.filtered.len() || row >= self.height.saturating_sub(FIRST_ROW + 4) {
                    return;
                }
                // The first click selects; clicking the selected row opens it.
                if i == self.cursor {
                    self.open_detail(self.filtered[i].clone());
                } else {
                    self.move_cursor(i);
                }
            }
        }
    }

    /// The whole screen, one string per row.
    pub fn view(&self) -> Vec<String> {
        let (w, h) = (self.width, self.height);
        let base = if self.gallery.is_some() {
            self.gallery_view()
        } else if self.detail.is_some() {
            self.detail_view()
        } else if self.preview_active() {
            self.split_view()
        } else {
            self.list_view(w, false)
        };
        let front = if self.palette.is_some() {
            return ui::overlay_at(base, &self.palette_view(), w, h, self.palette_top());
        } else if let Some(d) = &self.dialog {
            match d {
                Dialog::Feedback(f) => self.feedback_view(f),
                Dialog::Update => self.update_view(),
                Dialog::SignIn(s) => self.sign_in_view(s),
            }
        } else if self.merge.is_some() {
            self.merge_view()
        } else if self.comment.is_some() {
            self.comment_view()
        } else if self.confirm.is_some() {
            self.confirm_view()
        } else if self.help {
            self.help_view()
        } else if self.detail.as_ref().is_some_and(|v| v.picker.is_some()) {
            self.picker_view()
        } else {
            return base;
        };
        ui::overlay(base, &front, w, h)
    }

    fn confirm_view(&self) -> Vec<String> {
        let Some((action, pr)) = &self.confirm else {
            return Vec::new();
        };
        let th = theme();
        let n = pr.number;
        let (color, title, label) = match action {
            Confirm::Approve => (th.add_bar, format!("Approve PR #{n}?"), "Approve"),
            Confirm::Close => (th.del_bar, format!("Close PR #{n}?"), "Close PR"),
            Confirm::Draft => (
                th.thread_border,
                format!("Convert PR #{n} to draft?"),
                "Convert to draft",
            ),
            Confirm::Ready => (
                th.thread_border,
                format!("Mark PR #{n} ready for review?"),
                "Mark ready",
            ),
            Confirm::Workflows(ids) => (
                th.add_bar,
                format!("Approve {} on PR #{n}?", plural(ids.len(), "workflow")),
                "Approve and run",
            ),
        };
        let width = self.width.saturating_sub(6).clamp(30, 56);
        let about = format!("{} · {}", pr.slug(), pr.author_login());
        let body = [
            bold(color).render(&title),
            String::new(),
            ui::text_bold().render(&ellipsis(&pr.title, width)),
            ui::muted().render(&ellipsis(&about, width)),
            String::new(),
            ui::button_row(ui::button("y", color, label), "Cancel", "", width),
        ];
        ui::dialog(&body, color, width)
    }
}
