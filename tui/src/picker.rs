//! The reviewer picker, and what a PR's reviews and requests say about people.

use std::collections::{BTreeSet, HashMap, HashSet};

use sup_core::github::ReviewerCandidate;
use sup_core::model::{
    PR, PrDetail, RequestedReviewer, ReviewRequest, get_requested_reviewer_names, login,
};

use crate::ansi::{ellipsis, fit, pad};
use crate::app::App;
use crate::style::{bold, fg, idx};
use crate::term::Key;
use crate::theme::theme;
use crate::ui;

/// Each reviewer's latest state that counts, in the order they first reviewed.
#[derive(Default)]
pub struct Reviewed {
    pub order: Vec<String>,
    pub state: HashMap<String, String>,
}

impl Reviewed {
    pub fn of(&self, login: &str) -> &str {
        self.state.get(login).map_or("", String::as_str)
    }
}

/// A later comment doesn't override an approval; the author doesn't count.
pub fn latest_review_states(d: Option<&PrDetail>) -> Reviewed {
    let mut out = Reviewed::default();
    let Some(d) = d else { return out };
    for r in &d.reviews.nodes {
        let who = login(&r.author);
        if who.is_empty() || who == login(&d.author) || r.state == "PENDING" {
            continue;
        }
        match out.state.get_mut(who) {
            None => {
                out.order.push(who.to_string());
                out.state.insert(who.to_string(), r.state.clone());
            }
            Some(prev) => {
                if r.state != "COMMENTED" || prev == "COMMENTED" {
                    *prev = r.state.clone();
                }
            }
        }
    }
    out
}

/// Display names of people and teams still asked for a review.
pub fn requested_names(pr: &PR, d: Option<&PrDetail>) -> Vec<String> {
    let nodes = match d {
        Some(d) => &d.review_requests.nodes,
        None => &pr.review_requests.nodes,
    };
    nodes
        .iter()
        .map(|r| r.name().to_string())
        .filter(|n| !n.is_empty())
        .collect()
}

/// Pending review requests as candidate ids: a login, or "org/slug" for a team.
pub fn requested_ids(pr: &PR, d: Option<&PrDetail>) -> BTreeSet<String> {
    let Some(d) = d else {
        return get_requested_reviewer_names(pr)
            .split_whitespace()
            .map(str::to_string)
            .collect();
    };
    d.review_requests
        .nodes
        .iter()
        .filter_map(|n| n.requested_reviewer.as_ref())
        .filter_map(|r| match (r.login.as_str(), r.slug.as_str()) {
            ("", "") => None,
            ("", slug) => Some(format!("{}/{slug}", pr.repository.owner.login)),
            (login, _) => Some(login.to_string()),
        })
        .collect()
}

fn slug(id: &str) -> Option<&str> {
    id.split_once('/').map(|(_, slug)| slug)
}

fn change_requests(nodes: &mut Vec<ReviewRequest>, add: &[String], remove: &[String]) {
    let gone = |r: &RequestedReviewer| {
        remove.iter().any(|id| match slug(id) {
            None => r.login == *id,
            // List rows know a team only by name.
            Some(s) => r.login.is_empty() && (r.slug == s || (r.slug.is_empty() && r.name == s)),
        })
    };
    nodes.retain(|n| !n.requested_reviewer.as_ref().is_some_and(gone));
    for id in add {
        let r = match slug(id) {
            Some(s) => RequestedReviewer {
                name: s.into(),
                slug: s.into(),
                ..Default::default()
            },
            None => RequestedReviewer {
                login: id.clone(),
                ..Default::default()
            },
        };
        nodes.push(ReviewRequest {
            requested_reviewer: Some(r),
        });
    }
}

pub fn change_detail_reviewers(d: &mut PrDetail, add: &[String], remove: &[String]) {
    change_requests(&mut d.review_requests.nodes, add, remove);
}

/// Edits a list row's review requests, so its badge moves before GitHub answers.
pub fn change_row_reviewers(pr: &mut PR, add: &[String], remove: &[String]) {
    change_requests(&mut pr.review_requests.nodes, add, remove);
}

pub struct ReviewerPicker {
    pub loading: bool,
    /// Showing cached people while the fetch runs.
    pub stale: bool,
    pub err: Option<String>,
    people: Vec<ReviewerCandidate>,
    query: String,
    cursor: usize,
    selected: BTreeSet<String>,
    initial: BTreeSet<String>,
}

impl ReviewerPicker {
    pub fn new(pr: &PR, d: Option<&PrDetail>, cached: Vec<ReviewerCandidate>) -> ReviewerPicker {
        let initial = requested_ids(pr, d);
        let mut p = ReviewerPicker {
            loading: true,
            stale: false,
            err: None,
            people: Vec::new(),
            query: String::new(),
            cursor: 0,
            selected: initial.clone(),
            initial,
        };
        if !cached.is_empty() {
            p.set_candidates(cached, pr.author_login(), &latest_review_states(d));
            p.stale = true;
        }
        p
    }

    fn visible(&self) -> Vec<&ReviewerCandidate> {
        let q = self.query.to_lowercase();
        self.people
            .iter()
            .filter(|c| c.id.to_lowercase().contains(&q) || c.name.to_lowercase().contains(&q))
            .collect()
    }

    /// Who would be requested and who removed.
    fn changes(&self) -> (Vec<String>, Vec<String>) {
        (
            self.selected.difference(&self.initial).cloned().collect(),
            self.initial.difference(&self.selected).cloned().collect(),
        )
    }

    /// Requested people first, then suggested, then past reviewers; fixed once
    /// loaded so rows don't jump while toggling.
    pub fn set_candidates(
        &mut self,
        people: Vec<ReviewerCandidate>,
        author: &str,
        reviewed: &Reviewed,
    ) {
        let at = self.visible().get(self.cursor).map(|c| c.id.clone());
        let mut people: Vec<_> = people.into_iter().filter(|c| c.id != author).collect();
        let known: HashSet<String> = people.iter().map(|c| c.id.clone()).collect();
        // Requested reviewers may not be assignable (outside collaborators); keep them visible.
        for id in self.initial.iter().filter(|id| !known.contains(*id)) {
            people.push(ReviewerCandidate {
                id: id.clone(),
                team: id.contains('/'),
                ..Default::default()
            });
        }
        people.sort_by_cached_key(|c| {
            let rank = if self.initial.contains(&c.id) {
                0
            } else if c.suggested {
                1
            } else if !reviewed.of(&c.id).is_empty() {
                2
            } else if !c.team {
                3
            } else {
                4
            };
            (rank, c.id.to_lowercase())
        });
        self.people = people;
        self.loading = false;
        self.stale = false;
        self.err = None;
        if let Some(i) = at.and_then(|id| self.visible().iter().position(|c| c.id == id)) {
            self.cursor = i;
        }
    }
}

impl App {
    pub fn handle_picker_key(&mut self, key: Key) {
        let Some(v) = &mut self.detail else { return };
        let Some(p) = &mut v.picker else { return };
        let count = p.visible().len();
        let at_cursor = p.visible().get(p.cursor).map(|c| c.id.clone());
        match key.name.as_str() {
            "esc" => v.picker = None,
            "enter" => {
                let (mut add, mut remove) = p.changes();
                // Nothing toggled: Enter requests the highlighted person in one keystroke.
                if add.is_empty()
                    && remove.is_empty()
                    && let Some(id) = at_cursor
                {
                    p.selected.insert(id);
                    (add, remove) = p.changes();
                }
                v.picker = None;
                if add.is_empty() && remove.is_empty() {
                    return;
                }
                // Show the new reviewers now; a failure refetches the truth.
                if let Some(d) = &v.detail {
                    let mut d = (**d).clone();
                    change_detail_reviewers(&mut d, &add, &remove);
                    v.apply_detail(d.into());
                }
                let mut parts = Vec::new();
                if !add.is_empty() {
                    parts.push(format!("requested {}", add.join(", ")));
                }
                if !remove.is_empty() {
                    parts.push(format!("removed {}", remove.join(", ")));
                }
                let mut pr = v.pr.clone();
                change_row_reviewers(&mut pr, &add, &remove);
                self.status = format!("✓ Reviewers: {}", parts.join("; "));
                self.apply_rows(vec![pr.clone()]);
                self.save_reviewers(pr, add, remove);
            }
            "up" | "ctrl+p" | "ctrl+k" => p.cursor = p.cursor.saturating_sub(1),
            "down" | "ctrl+n" | "ctrl+j" => p.cursor = (p.cursor + 1).min(count.saturating_sub(1)),
            " " | "tab" => {
                if let Some(id) = at_cursor
                    && !p.selected.remove(&id)
                {
                    p.selected.insert(id);
                }
            }
            "ctrl+u" => {
                p.query.clear();
                p.cursor = 0;
            }
            "backspace" | "ctrl+h" => {
                if p.query.pop().is_some() {
                    p.cursor = 0;
                }
            }
            _ => {
                if let Some(t) = key.line_text() {
                    p.query.push_str(&t);
                    p.cursor = 0;
                }
            }
        }
    }

    pub fn picker_view(&self) -> Vec<String> {
        let Some(v) = &self.detail else {
            return Vec::new();
        };
        let Some(p) = &v.picker else {
            return Vec::new();
        };
        let th = theme();
        let width = self.width.saturating_sub(8).clamp(30, 76);
        let spin = self.spinner_frame();

        let mut title = ui::text_bold().render("Request reviewers");
        if p.stale {
            title += &ui::muted().render(&format!("  {spin} updating"));
        }
        let accent = ui::yellow_bold();
        let mut body = vec![
            title,
            String::new(),
            format!("{}{}{}", accent.render("› "), p.query, accent.render("█")),
            String::new(),
        ];
        let reviewed = latest_review_states(v.detail.as_deref());
        let people = p.visible();
        let list_h = self.height.saturating_sub(16).clamp(3, 14);
        match &p.err {
            _ if p.loading => {
                body.push(ui::orange().render(&format!("{spin} Loading people...")));
            }
            Some(e) if p.people.is_empty() => {
                body.push(ui::red().render(&ellipsis(&format!("Error: {e}"), width)));
            }
            _ if people.is_empty() => body.push(ui::meta().render("No matches.")),
            _ => {
                let start = (p.cursor + 1).saturating_sub(list_h);
                for (i, c) in people.iter().enumerate().skip(start).take(list_h) {
                    let on = i == p.cursor;
                    let caret = if on {
                        bold(idx(33)).render("» ")
                    } else {
                        "  ".into()
                    };
                    let mark = if p.selected.contains(&c.id) {
                        ui::green().render("[✓] ")
                    } else {
                        ui::meta().render("[ ] ")
                    };
                    let id_style = if on { bold(idx(15)) } else { fg(idx(252)) };
                    let mut tags = Vec::new();
                    match reviewed.of(&c.id) {
                        "APPROVED" => tags.push(ui::green().render("✓ approved")),
                        "CHANGES_REQUESTED" => tags.push(ui::red().render("✗ changes")),
                        "COMMENTED" => tags.push(ui::path().render("● commented")),
                        _ => {}
                    }
                    if c.suggested {
                        tags.push(ui::orange().render("suggested"));
                    }
                    if c.team {
                        tags.push(ui::path().render("team"));
                    }
                    let row = format!(
                        "{caret}{mark}{}{}{}",
                        id_style.render(&pad(&ellipsis(&c.id, 22), 24)),
                        ui::meta().render(&pad(&ellipsis(&c.name, 20), 22)),
                        tags.join("  ")
                    );
                    body.push(fit(&row, width));
                }
            }
        }
        // One size while loading and filtering.
        while body.len() < 4 + list_h {
            body.push(String::new());
        }
        body.push(String::new());
        let (add, remove) = p.changes();
        body.push(match &p.err {
            Some(e) if !p.people.is_empty() => {
                ui::red().render(&ellipsis(&format!("Error: {e}"), width))
            }
            _ => {
                let mut parts = Vec::new();
                if !add.is_empty() {
                    parts.push(ui::green().render(&format!("+ {}", add.join(", "))));
                }
                if !remove.is_empty() {
                    parts.push(ui::red().render(&format!("− {}", remove.join(", "))));
                }
                parts.join("   ")
            }
        });
        body.push(String::new());
        body.push(ui::button_row(
            ui::button("enter", th.add_bar, "Save"),
            "Cancel",
            "space pick many · ↑↓ move",
            width,
        ));
        ui::dialog(&body, th.thread_border, width)
    }
}
