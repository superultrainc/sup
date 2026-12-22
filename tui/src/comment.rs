//! The editor for a review comment or change request, with @-completion.

use std::collections::{HashMap, HashSet};

use sup_core::github::ReviewerCandidate;
use sup_core::model::{PR, PrDetail, login};

use crate::ansi::ellipsis;
use crate::app::{App, clip};
use crate::editor::Editor;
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
    ed: Editor,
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
        CommentDialog {
            action,
            pr,
            ed: Editor::new(text),
            people: Vec::new(),
            matches: Vec::new(),
            pick: 0,
        }
    }

    pub fn draft_key(action: &str, pr: &PR) -> String {
        format!("{action} {}", pr.key())
    }

    pub fn text(&self) -> String {
        self.ed.text()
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
        let mut i = self.ed.pos;
        while i > 0 && is_login_char(self.ed.buf[i - 1]) {
            i -= 1;
        }
        if i == 0 || self.ed.buf[i - 1] != '@' {
            return None;
        }
        // "a@b" is an email, not a mention.
        if i >= 2 {
            let before = self.ed.buf[i - 2];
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
        let q = self.ed.buf[start..self.ed.pos]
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
            self.ed.buf.splice(start..self.ed.pos, ins);
            self.ed.pos = end;
        }
        self.matches.clear();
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
            _ => {
                c.ed.edit(&key);
                c.complete();
            }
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
        let (mut lines, at) = c.ed.lines(width, true);
        if c.ed.is_empty() {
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
