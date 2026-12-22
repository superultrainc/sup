//! The Checks and Commits tabs.

use chrono::Local;
use sup_core::model::{CheckContext, PrDetail};

use crate::ansi::{ellipsis, fit};
use crate::app::{plural, rel_time};
use crate::style::{bold, fg};
use crate::theme::theme;
use crate::ui;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CheckState {
    Failed,
    Pending,
    Passed,
}

pub fn check_state(result: &str) -> CheckState {
    match result {
        "SUCCESS" | "NEUTRAL" | "SKIPPED" => CheckState::Passed,
        "FAILURE" | "ERROR" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED" | "STARTUP_FAILURE" => {
            CheckState::Failed
        }
        _ => CheckState::Pending,
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Counts {
    pub passed: usize,
    pub failed: usize,
    pub pending: usize,
}

pub fn count(checks: &[CheckContext]) -> Counts {
    let mut c = Counts::default();
    for check in checks {
        match check_state(&check.result()) {
            CheckState::Passed => c.passed += 1,
            CheckState::Failed => c.failed += 1,
            CheckState::Pending => c.pending += 1,
        }
    }
    c
}

/// The PR's checks, with runs held for approval counted as pending.
pub fn count_pr(d: &PrDetail) -> Counts {
    let mut c = count(d.checks());
    c.pending += d.runs_awaiting_approval().len();
    c
}

/// GitHub's row for workflows held until a maintainer approves them.
pub fn held_workflows(d: &PrDetail) -> Option<(String, &'static str)> {
    let n = d.runs_awaiting_approval().len();
    let why = match n {
        0 => return None,
        1 => "This workflow requires approval from a maintainer · ctrl+k to approve",
        _ => "These workflows require approval from a maintainer · ctrl+k to approve",
    };
    Some((format!("{} awaiting approval", plural(n, "workflow")), why))
}

fn icon(result: &str) -> String {
    match check_state(result) {
        CheckState::Passed => ui::green().render("✓"),
        CheckState::Failed => ui::red().render("✗"),
        CheckState::Pending => ui::orange().render("●"),
    }
}

fn label(result: &str) -> String {
    match result {
        "SUCCESS" => "Successful",
        "SKIPPED" => "Skipped",
        "NEUTRAL" => "Neutral",
        "FAILURE" | "ERROR" => "Failing",
        "CANCELLED" => "Cancelled",
        "TIMED_OUT" => "Timed out",
        "IN_PROGRESS" => "In progress",
        "QUEUED" | "PENDING" | "EXPECTED" | "WAITING" | "REQUESTED" => "Queued",
        other => return other.to_lowercase(),
    }
    .to_string()
}

type Laid = (Vec<String>, Vec<usize>);

fn message(s: &str) -> Laid {
    let line = format!("  {}", ui::muted().render(s));
    (vec![String::new(), line], Vec::new())
}

pub fn checks_tab(d: Option<&PrDetail>, width: usize) -> Laid {
    let Some(d) = d else { return Laid::default() };
    let th = theme();
    let checks = d.checks();
    let held = held_workflows(d);
    if checks.is_empty() && held.is_none() {
        return message("No checks reported on the latest commit.");
    }
    // Failures first, then running, then done, as GitHub orders them.
    let mut sorted: Vec<(String, &CheckContext)> = checks.iter().map(|c| (c.result(), c)).collect();
    sorted.sort_by_key(|(result, _)| check_state(result));

    let c = count_pr(d);
    let (title, color) = if c.failed > 0 {
        ("Some checks were not successful", th.del_bar)
    } else if c.pending > 0 {
        ("Some checks haven't completed yet", th.thread_border)
    } else {
        ("All checks have passed", th.add_bar)
    };
    let tally: Vec<String> = [
        (c.failed, "failing"),
        (c.pending, "pending"),
        (c.passed, "successful"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, word)| format!("{n} {word}"))
    .collect();
    let left = bold(color).render("● ") + &ui::text_bold().render(title);
    let right = ui::muted().render(&tally.join(", "));
    let held = held.into_iter().flat_map(|(title, why)| {
        [
            format!(
                "{}  {}",
                ui::orange().render("●"),
                ui::text_bold().render(&title)
            ),
            format!("   {}", ui::muted().render(why)),
        ]
    });
    let checks = sorted.iter().map(|(result, c)| {
        ui::right_align(
            &format!("{}  {}", icon(result), ui::text().render(&c.display_name())),
            &ui::muted().render(&label(result)),
            width - 4,
        )
    });
    let body: Vec<String> = held.chain(checks).collect();
    let mut lines = vec![String::new()];
    lines.extend(
        ui::header_card(&left, &right, &body, width, th.border)
            .into_iter()
            .map(|l| format!(" {l}")),
    );
    (lines, vec![0])
}

/// Commits grouped by day, like GitHub's Commits tab.
pub fn commits_tab(d: Option<&PrDetail>, width: usize) -> Laid {
    let Some(d) = d else { return Laid::default() };
    let commits = &d.all_commits.nodes;
    if commits.is_empty() {
        return message("No commits loaded. Press R to reload.");
    }
    let th = theme();
    let (text, muted) = (ui::text(), ui::muted());
    let bs = fg(th.border);
    let side = bs.render("│");
    let inner = width - 2;
    let rule = "─".repeat(inner);
    let day = |c: &sup_core::model::PrCommit| {
        c.commit
            .committed_date
            .map(|t| t.with_timezone(&Local).format("%b %-d, %Y").to_string())
            .unwrap_or_default()
    };

    let mut lines = Vec::new();
    let mut marks = Vec::new();
    for group in commits.chunk_by(|a, b| day(a) == day(b)) {
        lines.push(String::new());
        marks.push(lines.len());
        lines.push(muted.render(&format!("○  Commits on {}", day(&group[0]))));
        lines.push(bs.render(&format!("╭{rule}╮")));
        for (i, commit) in group.iter().enumerate() {
            let c = &commit.commit;
            if i > 0 {
                lines.push(bs.render(&format!("├{rule}┤")));
            }
            let sha = ui::chip(&c.abbreviated_oid, th.muted, th.chip_bg);
            let room = inner.saturating_sub(14).max(10);
            let headline = ui::text_bold().render(&ellipsis(&c.message_headline, room));
            lines.push(format!(
                "{side} {} {side}",
                ui::right_align(&headline, &sha, inner - 2)
            ));
            let mut meta = text.render(commit.author_name())
                + &muted.render(&format!(" committed {}", rel_time(c.committed_date)));
            if let Some(r) = &c.status_check_rollup {
                meta += &format!("  {}", icon(&r.state));
            }
            lines.push(format!("{side} {} {side}", fit(&meta, inner - 2)));
        }
        lines.push(bs.render(&format!("╰{rule}╯")));
    }
    (lines.into_iter().map(|l| format!(" {l}")).collect(), marks)
}
