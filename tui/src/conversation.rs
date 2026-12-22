//! The Conversation tab: description, timeline, merge box and sidebar.

use std::borrow::Cow;
use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sup_core::diffparse::parse_unified_diff;
use sup_core::highlight;
use sup_core::images::clean_body;
use sup_core::model::{Label, PrCommit, PrDetail, ReviewThread, login};

use crate::ansi::{self, ellipsis, fit};
use crate::app::{plural, rel_time};
use crate::checks;
use crate::detail::{DetailView, Tab};
use crate::diffview::{DiffRenderer, num_width};
use crate::images::rich_body;
use crate::picker::{latest_review_states, requested_names};
use crate::style::{Color, bold, fg, rgb, sty};
use crate::theme::theme;
use crate::ui;

type When = Option<DateTime<Utc>>;

enum Item<'a> {
    Lines(Vec<String>),
    Commit(&'a PrCommit),
}

impl DetailView {
    pub fn rebuild_conversation(&mut self) {
        let Some(d) = self.detail.clone() else {
            self.sidebar.clear();
            return self.pane().set(Vec::new(), Vec::new());
        };
        let th = theme();
        // Card width; every line gets a one-column left margin.
        let cw = self.main_width(Tab::Conversation) - 2;
        let mut lines = Vec::new();
        if self.sidebar_width() == 0 {
            self.sidebar.clear();
            lines.push(self.compact_sidebar(&d, cw));
            lines.push(String::new());
        } else {
            self.sidebar = self.build_sidebar(&d, self.sidebar_width());
        }

        // GitHub shows the description as the author's opening comment.
        let mut marks = vec![lines.len()];
        lines.extend(comment_card(
            &d,
            login(&d.author),
            d.created_at,
            &d.body,
            cw,
            true,
        ));

        let connector = fg(th.divider).render(" │");
        let items = timeline(&d, cw);
        let mut i = 0;
        while i < items.len() {
            lines.push(connector.clone());
            marks.push(lines.len());
            match &items[i].1 {
                Item::Lines(l) => {
                    lines.extend_from_slice(l);
                    i += 1;
                }
                // Consecutive commits collapse into one "added N commits" event.
                Item::Commit(_) => {
                    let run: Vec<&PrCommit> = items[i..]
                        .iter()
                        .map_while(|(_, item)| match item {
                            Item::Commit(c) => Some(*c),
                            Item::Lines(_) => None,
                        })
                        .collect();
                    lines.extend(commit_group(&run, cw));
                    i += run.len();
                }
            }
        }
        lines.push(connector);
        marks.push(lines.len());
        lines.extend(merge_box(&d, cw));
        let lines = lines.into_iter().map(|l| format!(" {l}")).collect();
        self.pane().set(lines, marks);
    }

    /// GitHub's right column: reviewers, assignees, labels.
    fn build_sidebar(&self, d: &PrDetail, width: usize) -> Vec<String> {
        let th = theme();
        let (text, muted) = (ui::text(), ui::muted());
        let heading = |title: &str, hint: &str| {
            ui::right_align(&bold(th.muted).render(title), &muted.render(hint), width)
        };
        let rule = fg(th.divider).render(&"─".repeat(width));

        let mut out = vec![heading("Reviewers", "r to edit")];
        for p in self.reviewers(d) {
            let status = match p.icon {
                Some(icon) => bold(p.color).render(icon),
                None => fg(p.color).render("pending"),
            };
            out.push(ui::right_align(
                &text.render(&ellipsis(&p.name, width - 10)),
                &status,
                width,
            ));
        }
        if out.len() == 1 {
            out.push(muted.render("No reviews"));
        }

        out.push(rule.clone());
        out.push(heading("Assignees", ""));
        if d.assignees.nodes.is_empty() {
            out.push(muted.render("No one assigned"));
        }
        for a in &d.assignees.nodes {
            out.push(text.render(&a.login));
        }

        out.push(rule.clone());
        out.push(heading("Labels", ""));
        if d.labels.nodes.is_empty() {
            out.push(muted.render("None yet"));
        }
        let mut line = String::new();
        for l in &d.labels.nodes {
            let c = label_chip(l, width);
            if !line.is_empty() && ansi::width(&line) + 1 + ansi::width(&c) > width {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line += &c;
        }
        if !line.is_empty() {
            out.push(line);
        }
        out.push(rule);
        out
    }

    /// The sidebar as one line, for narrow terminals.
    fn compact_sidebar(&self, d: &PrDetail, width: usize) -> String {
        let text = ui::text();
        let mut parts: Vec<String> = self
            .reviewers(d)
            .iter()
            .map(|p| match p.icon {
                Some(icon) => format!("{} {}", bold(p.color).render(icon), text.render(&p.name)),
                None => fg(p.color).render(&format!("○ {}", p.name)),
            })
            .collect();
        if parts.is_empty() {
            parts.push(ui::muted().render("No reviewers"));
        }
        parts.extend(d.labels.nodes.iter().map(|l| label_chip(l, width)));
        ui::right_align(&parts.join("  "), &ui::muted().render("r to edit"), width)
    }

    /// People who reviewed, then those still asked to.
    fn reviewers(&self, d: &PrDetail) -> Vec<Reviewer> {
        let th = theme();
        let reviewed = latest_review_states(Some(d));
        let mut out: Vec<Reviewer> = reviewed
            .order
            .iter()
            .map(|name| {
                let (icon, color) = match reviewed.of(name) {
                    "APPROVED" => ("✓", th.add_bar),
                    "CHANGES_REQUESTED" => ("✗", th.del_bar),
                    _ => ("●", th.muted),
                };
                Reviewer {
                    name: name.clone(),
                    icon: Some(icon),
                    color,
                }
            })
            .collect();
        for name in requested_names(&self.pr, Some(d)) {
            // Asked again after reviewing: what's pending matters more.
            let row = Reviewer {
                name,
                icon: None,
                color: th.thread_border,
            };
            match out.iter_mut().find(|p| p.name == row.name) {
                Some(p) => *p = row,
                None => out.push(row),
            }
        }
        out
    }
}

struct Reviewer {
    name: String,
    /// `None` while the review is still pending.
    icon: Option<&'static str>,
    color: Color,
}

fn comment_card(
    d: &PrDetail,
    author: &str,
    at: When,
    body: &str,
    width: usize,
    description: bool,
) -> Vec<String> {
    let muted = ui::muted();
    let left =
        ui::text_bold().render(author) + &muted.render(&format!(" commented {}", rel_time(at)));
    let right = if author == login(&d.author) {
        muted.render("Author")
    } else {
        String::new()
    };
    let mut md = rich_body(body, width - 4);
    if md.is_empty() && description {
        md = vec![sty(theme().muted, ui::NONE, false, true).render("No description provided.")];
    }
    ui::header_card(&left, &right, &md, width, theme().border)
}

fn timeline(d: &PrDetail, width: usize) -> Vec<(When, Item<'_>)> {
    let th = theme();
    let (text, muted) = (ui::text_bold(), ui::muted());
    let mut items: Vec<(When, Item)> = Vec::new();
    for c in &d.comments.nodes {
        let card = comment_card(d, login(&c.author), c.created_at, &c.body, width, false);
        items.push((c.created_at, Item::Lines(card)));
    }
    for r in &d.reviews.nodes {
        let empty = clean_body(&r.body).is_empty();
        // Empty COMMENTED reviews only wrap inline threads, which show on their own.
        if r.state == "PENDING" || (r.state == "COMMENTED" && empty) {
            continue;
        }
        let (icon, verb, color) = match r.state.as_str() {
            "APPROVED" => ("✓", "approved these changes", th.add_bar),
            "CHANGES_REQUESTED" => ("✗", "requested changes", th.del_bar),
            "DISMISSED" => ("●", "had a review dismissed", th.muted),
            _ => ("●", "reviewed", th.muted),
        };
        let who = text.render(login(&r.author));
        let when = rel_time(r.submitted_at);
        let lines = if empty {
            vec![format!(
                " {}  {who}{}",
                bold(color).render(icon),
                muted.render(&format!(" {verb} · {when}"))
            )]
        } else {
            let left = format!(
                "{} {who}{}",
                bold(color).render(icon),
                muted.render(&format!(" {verb} {when}"))
            );
            ui::header_card(&left, "", &rich_body(&r.body, width - 4), width, color)
        };
        items.push((r.submitted_at, Item::Lines(lines)));
    }
    for t in &d.review_threads.nodes {
        let Some(first) = t.comments.nodes.first() else {
            continue;
        };
        let lines = if t.is_resolved {
            // GitHub folds resolved conversations; the Files tab still shows them in full.
            let line = format!(
                " {}  {}{}{}",
                ui::green().render("✓"),
                muted.render("Resolved conversation on "),
                ui::path().render(&thread_location(t)),
                muted.render(&format!(" · {}", plural(t.comments.nodes.len(), "comment")))
            );
            vec![ansi::truncate(&line, width, "…")]
        } else {
            thread_card(t, width)
        };
        items.push((first.created_at, Item::Lines(lines)));
    }
    for c in &d.all_commits.nodes {
        items.push((c.commit.committed_date, Item::Commit(c)));
    }
    items.sort_by_key(|(at, _)| *at);
    items
}

fn commit_group(commits: &[&PrCommit], width: usize) -> Vec<String> {
    const SHOWN: usize = 5;
    let muted = ui::muted();
    let mut out = vec![format!(
        " {}  {}{}",
        muted.render("○"),
        ui::text_bold().render(commits[0].author_name()),
        muted.render(&format!(
            " added {} · {}",
            plural(commits.len(), "commit"),
            rel_time(commits[0].commit.committed_date)
        ))
    )];
    for c in commits.iter().take(SHOWN) {
        let room = width.saturating_sub(16).max(10);
        out.push(format!(
            "    {}  {}",
            muted.render(&c.commit.abbreviated_oid),
            ui::text().render(&ellipsis(&c.commit.message_headline, room))
        ));
    }
    if commits.len() > SHOWN {
        let more = format!("… {} more in Commits", commits.len() - SHOWN);
        out.push(format!("    {}", muted.render(&more)));
    }
    out
}

fn thread_location(t: &ReviewThread) -> String {
    match t.line.or(t.original_line) {
        Some(line) => format!("{}:{line}", t.path),
        None => t.path.clone(),
    }
}

/// GitHub's review thread box: file header, code context, then each comment.
fn thread_card(t: &ReviewThread, width: usize) -> Vec<String> {
    let th = theme();
    let muted = ui::muted();
    let right = if t.is_outdated {
        muted.render("Outdated")
    } else {
        String::new()
    };
    let mut body = thread_snippet(t, width - 4);
    for c in &t.comments.nodes {
        if !body.is_empty() {
            body.push(fg(th.divider).render(&"┄".repeat(width - 4)));
        }
        body.push(
            ui::text_bold().render(login(&c.author))
                + &muted.render(&format!(" {}", rel_time(c.created_at))),
        );
        body.extend(rich_body(&c.body, width - 4));
    }
    let left = fg(th.branch_fg).render(&thread_location(t));
    ui::header_card(&left, &right, &body, width, th.thread_border)
}

/// The last few diff lines a thread is attached to.
fn thread_snippet(t: &ReviewThread, width: usize) -> Vec<String> {
    const SHOWN: usize = 4;
    let Some(hunk) = t.comments.nodes.first().map(|c| &c.diff_hunk) else {
        return Vec::new();
    };
    if hunk.is_empty() {
        return Vec::new();
    }
    let p = &t.path;
    let mut files = parse_unified_diff(&format!(
        "diff --git a/{p} b/{p}\n--- a/{p}\n+++ b/{p}\n{hunk}"
    ));
    let Some(f) = files.first_mut() else {
        return Vec::new();
    };
    highlight::highlight_file(f, theme().code);
    let Some(h) = f.hunks.first() else {
        return Vec::new();
    };
    let r = DiffRenderer::new(width + 2, false, false);
    let nw = num_width(f);
    h.lines[h.lines.len().saturating_sub(SHOWN)..]
        .iter()
        .flat_map(|l| r.unified_rows(l, nw))
        .collect()
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Verdict {
    Good,
    Pending,
    Bad,
    Merged,
}

/// The status summary GitHub shows at the end of the conversation.
fn merge_box(d: &PrDetail, width: usize) -> Vec<String> {
    let th = theme();
    let rows = merge_box_rows(d);
    let has = |v| rows.iter().any(|r| r.0 == v);
    let border = if has(Verdict::Bad) {
        th.del_bar
    } else if has(Verdict::Pending) {
        th.thread_border
    } else {
        th.add_bar
    };
    let bs = fg(border);
    let side = bs.render("│");
    let inner = width - 2;
    let rule = "─".repeat(inner);
    let line = |s: &str| format!("{side} {} {side}", fit(s, inner - 2));
    let divider = bs.render(&format!("├{rule}┤"));
    let mut out = vec![bs.render(&format!("╭{rule}╮"))];
    for (i, (verdict, title, sub)) in rows.iter().enumerate() {
        if i > 0 {
            out.push(divider.clone());
        }
        let (icon, color) = match verdict {
            Verdict::Good => ("✓", th.add_bar),
            Verdict::Merged => ("✓", rgb(0x8957e5)),
            Verdict::Bad => ("✗", th.del_bar),
            Verdict::Pending => ("●", th.thread_border),
        };
        out.push(line(&format!(
            "{}  {}",
            bold(color).render(icon),
            ui::text_bold().render(title)
        )));
        if !sub.is_empty() {
            out.push(line(&format!("   {}", ui::muted().render(sub))));
        }
    }
    if d.state == "OPEN" {
        out.push(divider);
        let (key, action) = if d.is_draft {
            ("W", " mark ready for review")
        } else {
            ("m", " merge pull request")
        };
        out.push(line(
            &(bold(th.add_bar).render(key) + &ui::muted().render(action)),
        ));
    }
    out.push(bs.render(&format!("╰{rule}╯")));
    out
}

fn merge_box_rows(d: &PrDetail) -> Vec<(Verdict, Cow<'static, str>, String)> {
    let none = String::new;
    match d.state.as_str() {
        "MERGED" => {
            let title = "Pull request successfully merged and closed";
            return vec![(Verdict::Merged, title.into(), none())];
        }
        "CLOSED" => return vec![(Verdict::Bad, "Closed with unmerged commits".into(), none())],
        _ => {}
    }
    let mut rows = Vec::new();
    if d.is_draft {
        rows.push((
            Verdict::Pending,
            "This pull request is still a draft".into(),
            "Mark it ready to notify reviewers and allow merging".to_string(),
        ));
    }

    let reviewed = latest_review_states(Some(d));
    let by = |state: &str| -> Vec<&str> {
        reviewed
            .order
            .iter()
            .filter(|who| reviewed.of(who) == state)
            .map(String::as_str)
            .collect()
    };
    let (approvers, blockers) = (by("APPROVED"), by("CHANGES_REQUESTED"));
    let sub = |people: &[&str], text: String| {
        if people.is_empty() {
            String::new()
        } else {
            format!("{text} by {}", people.join(", "))
        }
    };
    rows.push(match d.review_decision.as_deref().unwrap_or_default() {
        "CHANGES_REQUESTED" => (
            Verdict::Bad,
            "Changes requested".into(),
            sub(
                &blockers,
                plural(blockers.len(), "review") + " requesting changes",
            ),
        ),
        _ if !blockers.is_empty() => (
            Verdict::Bad,
            "Changes requested".into(),
            sub(
                &blockers,
                plural(blockers.len(), "review") + " requesting changes",
            ),
        ),
        "REVIEW_REQUIRED" => (
            Verdict::Pending,
            "Review required".into(),
            "At least 1 approving review is required to merge".to_string(),
        ),
        decision if decision == "APPROVED" || !approvers.is_empty() => (
            Verdict::Good,
            "Changes approved".into(),
            sub(&approvers, plural(approvers.len(), "approving review")),
        ),
        _ => (Verdict::Pending, "No reviews yet".into(), none()),
    });

    let c = checks::count_pr(d);
    if c != checks::Counts::default() {
        rows.push(if c.failed > 0 {
            (
                Verdict::Bad,
                "Some checks were not successful".into(),
                format!(
                    "{} failing, {} successful, {} pending",
                    c.failed, c.passed, c.pending
                ),
            )
        } else if c.pending > 0 {
            (
                Verdict::Pending,
                "Some checks haven't completed yet".into(),
                format!("{} pending, {} successful", c.pending, c.passed),
            )
        } else {
            (
                Verdict::Good,
                "All checks have passed".into(),
                plural(c.passed, "successful check"),
            )
        });
    }

    if let Some((title, why)) = checks::held_workflows(d) {
        rows.push((Verdict::Pending, title.into(), why.into()));
    }

    rows.push(match d.mergeable.as_str() {
        "MERGEABLE" => (
            Verdict::Good,
            "This branch has no conflicts with the base branch".into(),
            none(),
        ),
        "CONFLICTING" => (
            Verdict::Bad,
            "This branch has conflicts that must be resolved".into(),
            none(),
        ),
        _ => (
            Verdict::Pending,
            "Checking for ability to merge…".into(),
            none(),
        ),
    });
    rows
}

fn label_chip(l: &Label, width: usize) -> String {
    let hex = u32::from_str_radix(&l.color, 16)
        .ok()
        .filter(|_| l.color.len() == 6);
    let (text, bg) = match hex {
        Some(h) => {
            let (r, g, b) = (h >> 16 & 0xff, h >> 8 & 0xff, h & 0xff);
            let light = (r * 299 + g * 587 + b * 114) / 1000 > 150;
            (rgb(if light { 0x1f2328 } else { 0xffffff }), rgb(h))
        }
        None => (theme().text, theme().chip_bg),
    };
    ui::chip(&ellipsis(&l.name, width.saturating_sub(2)), text, bg)
}

/// Counts comments per path, for the file tree.
pub fn threads_by_path(d: Option<&PrDetail>) -> HashMap<&str, usize> {
    let mut out = HashMap::new();
    for t in d.iter().flat_map(|d| &d.review_threads.nodes) {
        *out.entry(t.path.as_str()).or_default() += 1;
    }
    out
}
