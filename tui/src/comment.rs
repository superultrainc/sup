//! The editor for a review comment or change request, with @-completion.

use std::collections::{HashMap, HashSet};

use sup_core::github::ReviewerCandidate;
use sup_core::model::{PR, PrDetail, login};

use crate::ansi::{self, ellipsis};
use crate::app::{App, clip};
use crate::picker::requested_ids;
use crate::style::bold;
use crate::term::Key;
use crate::theme::theme;
use crate::ui;

const MAX_LINES: usize = 12;
const MAX_MATCHES: usize = 5;

pub struct CommentDialog {
    /// "comment" or "request-changes".
    pub action: &'static str,
    pub pr: PR,
    buf: Vec<char>,
    /// Cursor, as an index into `buf`.
    pos: usize,
    people: Vec<ReviewerCandidate>,
    /// Completions for the @-word at the cursor.
    matches: Vec<ReviewerCandidate>,
    pick: usize,
}

fn is_login_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '/' | '_')
}

impl CommentDialog {
    pub fn new(action: &'static str, pr: PR, text: &str) -> CommentDialog {
        let buf: Vec<char> = text.chars().collect();
        CommentDialog {
            action,
            pr,
            pos: buf.len(),
            buf,
            people: Vec::new(),
            matches: Vec::new(),
            pick: 0,
        }
    }

    pub fn draft_key(action: &str, pr: &PR) -> String {
        format!("{action} {}", pr.key())
    }

    pub fn text(&self) -> String {
        self.buf.iter().collect()
    }

    /// The PR's own participants first, then everyone else in the org.
    pub fn set_people(
        &mut self,
        org: Vec<ReviewerCandidate>,
        d: Option<&PrDetail>,
        current_user: &str,
    ) {
        let mut ids = vec![self.pr.author_login().to_string()];
        if let Some(d) = d {
            ids.extend(d.comments.nodes.iter().map(|c| login(&c.author).into()));
            ids.extend(d.reviews.nodes.iter().map(|r| login(&r.author).into()));
            for t in &d.review_threads.nodes {
                ids.extend(t.comments.nodes.iter().map(|c| login(&c.author).into()));
            }
        }
        ids.extend(requested_ids(&self.pr, d));
        // Participants come without display names; borrow them from the org list.
        let names: HashMap<&str, &str> = org
            .iter()
            .map(|c| (c.id.as_str(), c.name.as_str()))
            .collect();
        let near: Vec<_> = ids
            .into_iter()
            .map(|id| ReviewerCandidate {
                name: names.get(id.as_str()).map_or("", |n| n).to_string(),
                team: id.contains('/'),
                id,
                suggested: false,
            })
            .collect();
        let mut seen = HashSet::from([String::new(), current_user.to_string()]);
        self.people = near
            .into_iter()
            .chain(org)
            .filter(|c| seen.insert(c.id.clone()))
            .collect();
        self.complete();
    }

    /// Where the login being typed after an @ starts, if the cursor is in one.
    fn mention_start(&self) -> Option<usize> {
        let mut i = self.pos;
        while i > 0 && is_login_char(self.buf[i - 1]) {
            i -= 1;
        }
        if i == 0 || self.buf[i - 1] != '@' {
            return None;
        }
        // "a@b" is an email, not a mention.
        if i >= 2 {
            let before = self.buf[i - 2];
            if !before.is_whitespace() && !"([{\"'".contains(before) {
                return None;
            }
        }
        Some(i)
    }

    /// Login prefixes first, then matches anywhere in the login or name.
    fn complete(&mut self) {
        self.matches.clear();
        self.pick = 0;
        let Some(start) = self.mention_start() else {
            return;
        };
        let q = self.buf[start..self.pos]
            .iter()
            .collect::<String>()
            .to_lowercase();
        let (mut first, mut rest) = (Vec::new(), Vec::new());
        for c in &self.people {
            let id = c.id.to_lowercase();
            if id.starts_with(&q) {
                first.push(c.clone());
            } else if id.contains(&q) || c.name.to_lowercase().contains(&q) {
                rest.push(c.clone());
            }
        }
        first.append(&mut rest);
        first.truncate(MAX_MATCHES);
        self.matches = first;
    }

    /// Replaces the partial mention with the picked login and a space.
    fn accept(&mut self) {
        if let Some(start) = self.mention_start()
            && let Some(c) = self.matches.get(self.pick)
        {
            let ins: Vec<char> = format!("{} ", c.id).chars().collect();
            let end = start + ins.len();
            self.buf.splice(start..self.pos, ins);
            self.pos = end;
        }
        self.matches.clear();
    }

    fn insert(&mut self, s: &str) {
        let chars: Vec<char> = s.chars().collect();
        let n = chars.len();
        self.buf.splice(self.pos..self.pos, chars);
        self.pos += n;
    }

    fn delete_back_to(&mut self, from: usize) {
        self.buf.drain(from..self.pos);
        self.pos = from;
    }

    fn line_start(&self, mut p: usize) -> usize {
        while p > 0 && self.buf[p - 1] != '\n' {
            p -= 1;
        }
        p
    }

    fn line_end(&self, mut p: usize) -> usize {
        while p < self.buf.len() && self.buf[p] != '\n' {
            p += 1;
        }
        p
    }

    fn word_left(&self) -> usize {
        let mut p = self.pos;
        while p > 0 && self.buf[p - 1].is_whitespace() {
            p -= 1;
        }
        while p > 0 && !self.buf[p - 1].is_whitespace() {
            p -= 1;
        }
        p
    }

    fn word_right(&self) -> usize {
        let mut p = self.pos;
        while p < self.buf.len() && self.buf[p].is_whitespace() {
            p += 1;
        }
        while p < self.buf.len() && !self.buf[p].is_whitespace() {
            p += 1;
        }
        p
    }

    /// Moves a line up or down, keeping the column.
    fn move_line(&mut self, down: bool) {
        let start = self.line_start(self.pos);
        let col = self.pos - start;
        self.pos = if down {
            let end = self.line_end(self.pos);
            if end == self.buf.len() {
                end
            } else {
                (end + 1 + col).min(self.line_end(end + 1))
            }
        } else if start == 0 {
            0
        } else {
            (self.line_start(start - 1) + col).min(start - 1)
        };
    }

    fn edit(&mut self, key: &Key) {
        match key.name.as_str() {
            "enter" | "ctrl+j" => self.insert("\n"),
            "backspace" | "ctrl+h" if self.pos > 0 => self.delete_back_to(self.pos - 1),
            "delete" | "ctrl+d" if self.pos < self.buf.len() => {
                self.buf.remove(self.pos);
            }
            "alt+backspace" | "ctrl+w" => self.delete_back_to(self.word_left()),
            // cmd+backspace in most macOS terminals.
            "ctrl+u" => self.delete_back_to(self.line_start(self.pos)),
            "left" | "ctrl+b" => self.pos = self.pos.saturating_sub(1),
            "right" | "ctrl+f" => self.pos = (self.pos + 1).min(self.buf.len()),
            "alt+left" | "alt+b" => self.pos = self.word_left(),
            "alt+right" | "alt+f" => self.pos = self.word_right(),
            "home" | "ctrl+a" => self.pos = self.line_start(self.pos),
            "end" | "ctrl+e" => self.pos = self.line_end(self.pos),
            "up" => self.move_line(false),
            "down" => self.move_line(true),
            _ => {
                if let Some(t) = &key.text {
                    self.insert(&t.replace('\t', "    "));
                }
            }
        }
        self.complete();
    }

    /// The text wrapped to `width` with the cursor drawn as a block, and the
    /// line the cursor is on.
    fn lines(&self, width: usize) -> (Vec<String>, usize) {
        let text = ui::text();
        let block = |s: &str| format!("\x1b[7m{s}\x1b[0m");
        let mut out = Vec::new();
        let mut line = String::new();
        let mut col = 0;
        let mut cursor_line = 0;
        // Measured per cluster so wide characters and joined emoji wrap correctly.
        let all = self.text();
        let mut at = 0;
        for p in ansi::pieces(&all) {
            let ansi::Piece::Text(g, w) = p else { continue };
            let n = g.chars().count();
            let here = (at..at + n).contains(&self.pos);
            at += n;
            if g == "\n" {
                if here {
                    cursor_line = out.len();
                    line += &block(" ");
                }
                out.push(std::mem::take(&mut line));
                col = 0;
                continue;
            }
            if col + w > width {
                out.push(std::mem::take(&mut line));
                col = 0;
            }
            if here {
                cursor_line = out.len();
                line += &block(g);
            } else {
                text.push(&mut line, g);
            }
            col += w;
        }
        if self.pos == self.buf.len() {
            if col >= width {
                out.push(std::mem::take(&mut line));
            }
            cursor_line = out.len();
            line += &block(" ");
        }
        out.push(line);
        (out, cursor_line)
    }
}

impl App {
    /// Opens the editor, restoring an unsent draft.
    pub fn open_comment(&mut self, action: &'static str, pr: PR) {
        let text = self
            .drafts
            .get(&CommentDialog::draft_key(action, &pr))
            .cloned()
            .unwrap_or_default();
        let mut c = CommentDialog::new(action, pr.clone(), &text);
        self.status.clear();
        let people = self.cached_people(&pr.repository.owner.login);
        let detail = self.cache.get(&pr.key()).and_then(|e| e.detail.clone());
        let have_people = !people.is_empty();
        c.set_people(people, detail.as_deref(), &self.current_user);
        self.comment = Some(c);
        if !have_people {
            self.fetch_people(pr);
        }
    }

    pub fn handle_comment_key(&mut self, key: Key) {
        let Some(c) = &mut self.comment else { return };
        if !c.matches.is_empty() {
            match key.name.as_str() {
                "tab" | "enter" => return c.accept(),
                "up" | "ctrl+p" => {
                    c.pick = c.pick.saturating_sub(1);
                    return;
                }
                "down" | "ctrl+n" => {
                    c.pick = (c.pick + 1).min(c.matches.len() - 1);
                    return;
                }
                "esc" => return c.matches.clear(),
                _ => {}
            }
        }
        let draft = CommentDialog::draft_key(c.action, &c.pr);
        match key.name.as_str() {
            "esc" => {
                // Keep the text so reopening picks up where it left off.
                self.drafts.insert(draft, c.text());
                self.comment = None;
            }
            "ctrl+s" | "alt+enter" => {
                let body = c.text().trim().to_string();
                if body.is_empty() {
                    return;
                }
                let (action, pr) = (c.action, c.pr.clone());
                self.drafts.remove(&draft);
                self.comment = None;
                self.submit_review(action, pr, body);
            }
            _ => c.edit(&key),
        }
    }

    pub fn comment_view(&self) -> Vec<String> {
        let Some(c) = &self.comment else {
            return Vec::new();
        };
        let th = theme();
        let width = self.width.saturating_sub(6).clamp(30, 72);
        let (color, label) = match c.action {
            "request-changes" => (th.del_bar, "Request changes"),
            _ => (th.thread_border, "Comment"),
        };
        let title = format!("{label} on PR #{}", c.pr.number);
        let mut body = vec![
            bold(color).render(&title),
            ui::muted().render(&ellipsis(&c.pr.title, width)),
            String::new(),
        ];
        let (mut lines, at) = c.lines(width);
        if c.buf.is_empty() {
            lines[0] += &ui::muted().render("Write a comment, @ to mention");
        }
        let top = (at + 1).saturating_sub(MAX_LINES);
        lines.drain(..top);
        lines.truncate(MAX_LINES);
        while lines.len() < 4 {
            lines.push(String::new());
        }
        body.extend(lines);

        if !c.matches.is_empty() {
            body.push(String::new());
            for (i, m) in c.matches.iter().enumerate() {
                let id = format!("@{}", m.id);
                let mut row = if i == c.pick {
                    bold(color).render("› ") + &ui::text_bold().render(&id)
                } else {
                    format!("  {}", ui::text().render(&id))
                };
                if !m.name.is_empty() {
                    row += &format!("  {}", ui::muted().render(&m.name));
                }
                body.push(clip(&row, width));
            }
        }
        let hint = if c.matches.is_empty() {
            "enter newline"
        } else {
            "tab/enter pick · ↑↓ choose"
        };
        body.push(String::new());
        body.push(ui::button_row(
            ui::button("ctrl+s", color, label),
            "Close",
            hint,
            width,
        ));
        ui::dialog(&body, color, width)
    }
}
