//! The PR list: columns, filter line, preview split and footer.

use std::fmt::Write;

use sup_core::model::{PR, StatusKind, get_reviewer};

use crate::ansi::{self, ellipsis, fit, pad, push_ellipsis, push_spaces, spaces};
use crate::app::{App, clip};
use crate::style::{Painter, bold, fg, idx};
use crate::theme::theme;
use crate::ui::{self, NONE};

/// Rows above the first PR: blank, filter, header, rule.
pub const FIRST_ROW: usize = 4;
const GAP: usize = 2;

/// Badge text, color, and color when selected.
pub fn badge(kind: StatusKind) -> (&'static str, u8, u8) {
    match kind {
        StatusKind::Draft => ("[Draft]", 241, 250),
        StatusKind::Approved => ("[Approved]", 78, 114),
        StatusKind::Denied => ("[Denied]", 196, 203),
        StatusKind::Commented => ("[Commented]", 117, 159),
        StatusKind::Review => ("[Review]", 214, 221),
        StatusKind::Open => ("[Open]", 39, 81),
        StatusKind::Pending => ("[…]", 238, 244),
        StatusKind::Merging => ("[Merging]", 141, 183),
    }
}

/// Column widths including the gap after each; 0 hides a column.
#[derive(Debug, PartialEq, Eq)]
struct Columns {
    status: usize,
    num: usize,
    repo: usize,
    title: usize,
    author: usize,
    reviewer: usize,
    branch: usize,
    adds: usize,
    dels: usize,
}

/// Appends `text` cut to its column of `w`, with the gap kept clear.
fn push_cell(row: &mut String, style: &Painter, text: &str, w: usize) {
    if w == 0 {
        return;
    }
    style.wrap(row, |row| {
        let used = push_ellipsis(row, text, w.saturating_sub(GAP));
        push_spaces(row, w - used);
    });
}

/// Characters in `n` written out.
fn digits(n: i64) -> usize {
    let digits = n.unsigned_abs().checked_ilog10().unwrap_or(0) + 1;
    digits as usize + usize::from(n < 0)
}

impl App {
    /// Sizes columns to the widest value in the filtered list, not just the
    /// visible rows, so they don't shift while scrolling.
    fn columns(&self, width: usize) -> Columns {
        // Header widths plus a sort arrow.
        let mut c = Columns {
            status: 8,
            num: 3,
            repo: 6,
            title: 5,
            author: 8,
            reviewer: 10,
            branch: 8,
            adds: 1,
            dels: 1,
        };
        for pr in &self.filtered {
            let grow = |col: &mut usize, w: usize| *col = (*col).max(w);
            grow(&mut c.status, ansi::width(badge(self.row_kind(pr)).0));
            grow(&mut c.num, digits(pr.number) + 1);
            grow(&mut c.repo, ansi::width(&pr.repository.name));
            grow(&mut c.title, ansi::width(&pr.title));
            grow(&mut c.author, ansi::width(pr.author_login()));
            grow(&mut c.reviewer, ansi::width(get_reviewer(pr)));
            grow(&mut c.branch, ansi::width(&pr.head_ref_name));
            if !pr.partial {
                grow(&mut c.adds, digits(pr.additions) + 1);
                grow(&mut c.dels, digits(pr.deletions) + 1);
            }
        }
        c.status += GAP;
        c.num += GAP;
        c.repo = c.repo.min(24) + GAP;
        c.author = c.author.min(16) + GAP;
        c.reviewer = c.reviewer.min(16) + GAP;
        c.branch = c.branch.min(32) + GAP;

        // The title is what people read, so it gets about 45% of the row
        // before the others give way: branch, reviewer and repo shrink first,
        // then branch, reviewer and author drop out.
        let fixed = 2 + c.status + c.num + c.adds + 1 + c.dels;
        let others = c.repo + c.author + c.reviewer + c.branch;
        let mut avail = width as isize - (fixed + others) as isize;
        let want = (c.title + GAP).min((width * 45 / 100).max(30)) as isize;
        for (col, min) in [(3, 18), (2, 12), (0, 16), (3, 0), (2, 0), (1, 0), (0, 12)] {
            let col = match col {
                0 => &mut c.repo,
                1 => &mut c.author,
                2 => &mut c.reviewer,
                _ => &mut c.branch,
            };
            if avail >= want || *col <= min {
                continue;
            }
            let next = if min == 0 {
                0
            } else {
                (*col as isize - (want - avail)).max(min as isize) as usize
            };
            avail += (*col - next) as isize;
            *col = next;
        }
        c.title = (c.title as isize + GAP as isize).min(avail).max(20) as usize;
        c
    }

    /// PRs that fit on screen.
    fn visible_rows(&self) -> usize {
        match self.height.saturating_sub(8) {
            n if n < 5 => 15.min(self.height.saturating_sub(FIRST_ROW + 4).max(1)),
            n => n,
        }
    }

    /// Index of the first visible PR.
    pub fn list_start(&self) -> usize {
        (self.cursor + 1).saturating_sub(self.visible_rows())
    }

    fn filter_line(&self) -> String {
        if self.filter_mode {
            return format!("  / {}█", self.filter.filter_text);
        }
        let parts = self.filter.active_labels();
        if parts.is_empty() {
            return String::new();
        }
        format!("  Filter: {}", parts.join(" "))
    }

    /// The list at `width`; `compact` is the narrow form beside the preview.
    pub fn list_view(&self, width: usize, compact: bool) -> Vec<String> {
        let dim = fg(idx(240));
        let row_w = if compact {
            width.saturating_sub(2)
        } else {
            width.saturating_sub(2).max(60)
        };
        // The narrow form has fixed columns.
        let cols = (!compact).then(|| self.columns(width));
        let label = |h: &str| self.sort.header_label(h);
        let header = if let Some(cols) = &cols {
            let mut h = "  ".to_string();
            for (name, w) in [
                ("STATUS", cols.status),
                ("#", cols.num),
                ("REPO", cols.repo),
                ("TITLE", cols.title),
                ("AUTHOR", cols.author),
                ("REVIEWER", cols.reviewer),
                ("BRANCH", cols.branch),
            ] {
                if w > 0 {
                    h += &pad(&label(name), w);
                }
            }
            h + &label("+/-")
        } else {
            format!(
                "  {}{}{}",
                pad(&label("STATUS"), COMPACT_STATUS),
                pad(&label("#"), COMPACT_NUM),
                label("TITLE")
            )
        };
        let mut out = vec![
            String::new(),
            ui::yellow_bold().render(&self.filter_line()),
            dim.render(&header),
            dim.render(&format!("  {}", "─".repeat(row_w))),
        ];

        if let Some(e) = &self.err {
            out.push(String::new());
            out.push(format!("  Error: {}", ellipsis(e, row_w.saturating_sub(7))));
            out.push(String::new());
            out.push(ui::meta().render(if self.signed_out {
                "  Press R to sign in, q to quit."
            } else {
                "  Press R to retry, q to quit."
            }));
            return out;
        }
        if self.loading {
            let line = format!("  {} Loading...", self.spinner_frame());
            out.push(ui::orange().render(&line));
            return out;
        }
        if self.filtered.is_empty() {
            out.push("  No PRs found.".to_string());
        }
        let start = self.list_start();
        let rows = self.filtered.iter().enumerate().skip(start);
        for (i, pr) in rows.take(self.visible_rows()) {
            let selected = i == self.cursor;
            out.push(match &cols {
                Some(cols) => self.full_row(pr, selected, cols, row_w),
                None => self.compact_row(pr, selected, row_w),
            });
        }
        out.push(String::new());
        out.push(self.list_footer(row_w));
        let hints = if compact {
            "  space: close · ctrl+d/u: scroll · v: open"
        } else {
            "  ctrl+k: commands · /: filter · space: preview · enter: open · ?: help"
        };
        out.push(ui::meta().render(&clip(hints, row_w)));
        out
    }

    fn full_row(&self, pr: &PR, selected: bool, c: &Columns, width: usize) -> String {
        let (label, color, color_sel) = badge(self.row_kind(pr));
        // Colors of badge, main text, author, reviewer, branch, additions, deletions.
        let style = |normal: u8, sel: u8| -> &'static Painter {
            if selected {
                bold(idx(sel))
            } else {
                fg(idx(normal))
            }
        };
        let main = style(252, 15);
        let author = if selected { bold(NONE) } else { fg(idx(240)) };
        let mut row = String::with_capacity(width + 192);
        if selected {
            bold(idx(33)).push(&mut row, "» ");
        } else {
            row.push_str("  ");
        }
        style(color, color_sel).push(&mut row, label);
        push_spaces(&mut row, c.status.saturating_sub(ansi::width(label)));
        main.wrap(&mut row, |row| {
            let _ = write!(row, "#{}", pr.number);
            push_spaces(row, c.num.saturating_sub(digits(pr.number) + 1));
        });
        push_cell(&mut row, main, &pr.repository.name, c.repo);
        push_cell(&mut row, main, &pr.title, c.title);
        push_cell(&mut row, author, pr.author_login(), c.author);
        push_cell(&mut row, style(214, 221), get_reviewer(pr), c.reviewer);
        push_cell(&mut row, style(141, 183), &pr.head_ref_name, c.branch);
        // A count flush right in its column; a partial PR has none yet.
        let count = |row: &mut String, style: &Painter, sign: char, n: i64, w: usize| {
            style.wrap(row, |row| {
                if pr.partial {
                    push_spaces(row, w);
                } else {
                    push_spaces(row, w.saturating_sub(digits(n) + 1));
                    let _ = write!(row, "{sign}{n}");
                }
            });
        };
        count(&mut row, style(78, 114), '+', pr.additions, c.adds);
        row.push(' ');
        count(&mut row, style(196, 203), '-', pr.deletions, c.dels);
        // Every column is exactly its width, so the row needs no measuring.
        let cells = [
            c.status, c.num, c.repo, c.title, c.author, c.reviewer, c.branch, c.adds, c.dels,
        ];
        push_spaces(
            &mut row,
            width.saturating_sub(3 + cells.iter().sum::<usize>()),
        );
        row
    }

    /// Status, number and title.
    fn compact_row(&self, pr: &PR, selected: bool, width: usize) -> String {
        let (label, color, color_sel) = badge(self.row_kind(pr));
        let fill = spaces(COMPACT_STATUS.saturating_sub(ansi::width(label)));
        let num = pad(&format!("#{}", pr.number), COMPACT_NUM);
        let room = width.saturating_sub(COMPACT_STATUS + COMPACT_NUM).max(4);
        let title = ellipsis(&pr.title, room);
        if selected {
            return format!(
                "{}{}{fill}{}",
                bold(idx(33)).render("» "),
                bold(idx(color_sel)).render(label),
                bold(idx(15)).render(&(num + &title))
            );
        }
        format!(
            "  {}{fill}{}{}",
            fg(idx(color)).render(label),
            fg(idx(240)).render(&num),
            fg(idx(252)).render(&title)
        )
    }

    fn list_footer(&self, width: usize) -> String {
        let (shown, all) = (self.filtered.len(), self.prs.len());
        let mut line = if shown == all {
            format!("  {all} PRs")
        } else {
            format!("  {shown} of {all} PRs")
        };
        let merging = self.merging_text();
        if !merging.is_empty() {
            line += &ui::orange().render(&format!("  {merging}"));
        }
        if !self.status.is_empty() {
            let room = width.saturating_sub(ansi::width(&line) + 4);
            return format!("{line}  {}", ui::banner(&ellipsis(&self.status, room)));
        }
        if self.refreshing {
            let text = format!("  {} Refreshing", self.spinner_frame());
            return line + &ui::orange().render(&text);
        }
        let mut quiet = self.freshness();
        // The hint shows only when nothing else is going on, and only if it fits.
        if !self.update_hint.is_empty() && merging.is_empty() {
            let both = if quiet.is_empty() {
                self.update_hint.clone()
            } else {
                format!("{quiet} · {}", self.update_hint)
            };
            if ansi::width(&line) + 2 + ansi::width(&both) <= width {
                quiet = both;
            }
        }
        if !quiet.is_empty() {
            line += &fg(idx(240)).render(&format!("  {quiet}"));
        }
        line
    }

    /// The list on the left, the cursor's PR on the right.
    pub fn split_view(&self) -> Vec<String> {
        let list_w = self.preview_list_width();
        let left = self.list_view(list_w, true);
        let right = match &self.preview {
            Some(v) => v.rows(self.width - list_w - 1, self.height, self.spinner_frame()),
            None => Vec::new(),
        };
        let divider = fg(theme().divider).render("│");
        let blank = String::new();
        (0..self.height)
            .map(|i| {
                format!(
                    "{}{divider}{}",
                    fit(left.get(i).unwrap_or(&blank), list_w),
                    right.get(i).unwrap_or(&blank)
                )
            })
            .collect()
    }
}

const COMPACT_STATUS: usize = 13;
const COMPACT_NUM: usize = 7;
