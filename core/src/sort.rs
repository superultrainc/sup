//! PR list sorting.

use std::cmp::Ordering;

use crate::model::{PR, get_reviewer, status_kind};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SortColumn {
    RecentlyUpdated = 0,
    Status = 1,
    Number = 2,
    Repo = 3,
    Title = 4,
    Author = 5,
    Reviewer = 6,
    Branch = 7,
    Size = 8,
}

impl SortColumn {
    pub const ALL: [SortColumn; 9] = [
        SortColumn::RecentlyUpdated,
        SortColumn::Status,
        SortColumn::Number,
        SortColumn::Repo,
        SortColumn::Title,
        SortColumn::Author,
        SortColumn::Reviewer,
        SortColumn::Branch,
        SortColumn::Size,
    ];

    pub fn name(self) -> &'static str {
        match self {
            SortColumn::RecentlyUpdated => "recently updated",
            SortColumn::Status => "status",
            SortColumn::Number => "number",
            SortColumn::Repo => "repo",
            SortColumn::Title => "title",
            SortColumn::Author => "author",
            SortColumn::Reviewer => "reviewer",
            SortColumn::Branch => "branch",
            SortColumn::Size => "size",
        }
    }

    pub fn header(self) -> &'static str {
        match self {
            SortColumn::RecentlyUpdated => "",
            SortColumn::Status => "STATUS",
            SortColumn::Number => "#",
            SortColumn::Repo => "REPO",
            SortColumn::Title => "TITLE",
            SortColumn::Author => "AUTHOR",
            SortColumn::Reviewer => "REVIEWER",
            SortColumn::Branch => "BRANCH",
            SortColumn::Size => "+/-",
        }
    }

    pub fn compare(self, a: &PR, b: &PR) -> Ordering {
        match self {
            SortColumn::RecentlyUpdated => cmp_time_desc(a, b),
            SortColumn::Status => status_kind(a).sort_rank().cmp(&status_kind(b).sort_rank()),
            SortColumn::Number => b.number.cmp(&a.number),
            SortColumn::Repo => cmp_text(&a.repository.name, &b.repository.name),
            SortColumn::Title => cmp_text(&a.title, &b.title),
            SortColumn::Author => cmp_text(a.author_login(), b.author_login()),
            SortColumn::Reviewer => cmp_text(get_reviewer(a), get_reviewer(b)),
            SortColumn::Branch => cmp_text(&a.head_ref_name, &b.head_ref_name),
            SortColumn::Size => (b.additions + b.deletions).cmp(&(a.additions + a.deletions)),
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SortState {
    pub by: SortColumn,
    pub reverse: bool,
}

impl Default for SortState {
    fn default() -> Self {
        Self {
            by: SortColumn::RecentlyUpdated,
            reverse: false,
        }
    }
}

impl SortState {
    pub fn pick(&mut self, col: SortColumn) {
        if self.by == col {
            self.reverse = !self.reverse;
        } else {
            self.by = col;
            self.reverse = false;
        }
    }

    /// Marks the sorted column header: `↓` natural order, `↑` reversed.
    #[allow(dead_code)]
    pub fn header_label(&self, header: &str) -> String {
        if self.by.header() != header {
            return header.to_string();
        }
        if self.reverse {
            format!("{header} ↑")
        } else {
            format!("{header} ↓")
        }
    }
}

/// Case-insensitive A→Z with blanks last, without allocating.
pub fn cmp_text(a: &str, b: &str) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        _ => {}
    }
    for (i, (&x, &y)) in a.as_bytes().iter().zip(b.as_bytes()).enumerate() {
        if !x.is_ascii() || !y.is_ascii() {
            // Everything before `i` is ASCII, so `i` starts a char in both.
            return cmp_unicode(a, b, i);
        }
        let c = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
        if c != Ordering::Equal {
            return c;
        }
    }
    a.len().cmp(&b.len())
}

fn cmp_unicode(a: &str, b: &str, from: usize) -> Ordering {
    // `Σ` lowercases differently at the end of a word, which only `str::to_lowercase` knows.
    if a.contains('Σ') || b.contains('Σ') {
        return a.to_lowercase().cmp(&b.to_lowercase());
    }
    // UTF-8 byte order is code point order.
    let lower = |s| str::chars(s).flat_map(char::to_lowercase);
    lower(&a[from..]).cmp(lower(&b[from..]))
}

fn cmp_time_desc(a: &PR, b: &PR) -> Ordering {
    b.updated_at.cmp(&a.updated_at)
}

pub fn sort_prs(prs: &mut [PR], state: SortState) {
    // A PR is a few hundred bytes: order indices, then move each row once.
    let mut order: Vec<u32> = (0..prs.len() as u32).collect();
    order.sort_by(|&a, &b| compare_rows(&prs[a as usize], &prs[b as usize], state));
    for i in 0..order.len() {
        // Rows before `i` are placed; follow the swaps to where this one went.
        let mut from = order[i] as usize;
        while from < i {
            from = order[from] as usize;
        }
        prs.swap(i, from);
        order[i] = from as u32;
    }
}

fn compare_rows(a: &PR, b: &PR, state: SortState) -> Ordering {
    if state.by == SortColumn::RecentlyUpdated && a.is_draft != b.is_draft {
        return a.is_draft.cmp(&b.is_draft);
    }
    let mut r = state.by.compare(a, b);
    if state.reverse {
        r = r.reverse();
    }
    if r != Ordering::Equal {
        return r;
    }
    let t = cmp_time_desc(a, b);
    if t != Ordering::Equal {
        return t;
    }
    a.repository
        .owner
        .login
        .cmp(&b.repository.owner.login)
        .then_with(|| a.repository.name.cmp(&b.repository.name))
        .then_with(|| a.number.cmp(&b.number))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Actor, Owner, Pull, Repository, RequestedReviewer, ReviewRequest};

    fn test_pr(
        repo: &str,
        author: &str,
        num: i64,
        draft: bool,
        decision: &str,
        reviewers: &[&str],
    ) -> PR {
        let mut pr = PR::from(Pull {
            number: num,
            is_draft: draft,
            review_decision: if decision.is_empty() {
                None
            } else {
                Some(decision.to_string())
            },
            author: Some(Actor {
                login: author.to_string(),
            }),
            repository: Repository {
                name: repo.to_string(),
                owner: Owner {
                    login: "acme".to_string(),
                },
            },
            ..Default::default()
        });
        for r in reviewers {
            pr.review_requests.nodes.push(ReviewRequest {
                requested_reviewer: Some(RequestedReviewer {
                    login: (*r).to_string(),
                    ..Default::default()
                }),
            });
            pr.review_requests.total_count += 1;
        }
        pr
    }

    #[test]
    fn test_sort_by_column() {
        let mut a = test_pr("web", "zed", 1, false, "", &["amy"]);
        let mut b = test_pr("api", "bob", 3, true, "APPROVED", &[]);
        let mut c = test_pr("Cli", "amy", 2, false, "CHANGES_REQUESTED", &["carl"]);
        a.additions = 10;
        b.additions = 500;
        c.additions = 50;

        let cases = [
            (SortColumn::Repo, false, [3, 2, 1]),
            (SortColumn::Repo, true, [1, 2, 3]),
            (SortColumn::Author, false, [2, 3, 1]),
            (SortColumn::Number, false, [3, 2, 1]),
            (SortColumn::Size, false, [3, 2, 1]),
            (SortColumn::Reviewer, false, [1, 2, 3]),
            (SortColumn::Status, false, [1, 2, 3]),
        ];

        for (col, rev, want) in cases {
            let mut prs = vec![a.clone(), b.clone(), c.clone()];
            sort_prs(
                &mut prs,
                SortState {
                    by: col,
                    reverse: rev,
                },
            );
            let got: Vec<i64> = prs.iter().map(|p| p.number).collect();
            assert_eq!(got, want, "sort by {:?} (rev {})", col, rev);
        }
    }

    #[test]
    fn cmp_text_matches_lowercasing_both() {
        let words = [
            "", "a", "A", "ab", "aB", "é", "É", "éa", "Éb", "az", "a€", "İ", "i", "i̇x", "K", "k",
            "ΟΔΟΣ", "οδος", "οδοσ", "Σ", "σa", "ß", "ẞ", "🚀", "A🚀", "a🚀b",
        ];
        for a in words {
            for b in words {
                let want = match (a.is_empty(), b.is_empty()) {
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    _ => a.to_lowercase().cmp(&b.to_lowercase()),
                };
                assert_eq!(cmp_text(a, b), want, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn test_sort_header_toggle() {
        let mut s = SortState::default();
        assert_eq!(s.header_label("REPO"), "REPO");
        s.pick(SortColumn::Repo);
        assert_eq!(s.header_label("REPO"), "REPO ↓");
        assert_eq!(s.header_label("TITLE"), "TITLE");
        s.pick(SortColumn::Repo);
        assert_eq!(s.header_label("REPO"), "REPO ↑");
    }
}
