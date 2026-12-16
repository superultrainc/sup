//! Composable PR list filtering, ported 1:1 from `main.go` and `filter_test.go`.

use std::collections::HashSet;

use crate::model::{
    PR, get_all_reviewer_names, get_requested_reviewer_names, status_label_for_filter,
};

pub const STATUS_FILTERS: [&str; 6] = [
    "approved",
    "denied",
    "review",
    "commented",
    "open",
    "draft",
];

pub fn index_of_status(name: &str) -> Option<usize> {
    STATUS_FILTERS.iter().position(|&s| s == name)
}

/// Resolved set of active constraints. Every non-empty field must match (AND).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrFilter {
    pub repo: String,
    pub author: String,
    pub reviewer: String,
    pub status: String,
    pub text: String,
}

#[inline]
fn eq_ignore_case(a: &str, b_lower: &str) -> bool {
    if a.is_ascii() && b_lower.is_ascii() {
        a.eq_ignore_ascii_case(b_lower)
    } else {
        a.to_lowercase() == b_lower
    }
}

/// Zero-allocation case-insensitive substring check (ASCII fast path, Unicode fallback).
#[inline]
fn contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let hb = haystack.as_bytes();
        let nb = needle_lower.as_bytes();
        if nb.len() > hb.len() {
            return false;
        }
        let first = nb[0];
        let limit = hb.len() - nb.len();
        for i in 0..=limit {
            if hb[i].to_ascii_lowercase() == first
                && hb[i..i + nb.len()].eq_ignore_ascii_case(nb)
            {
                return true;
            }
        }
        false
    } else {
        haystack.to_lowercase().contains(needle_lower)
    }
}

fn pr_number_matches(number: i64, needle_lower: &str) -> bool {
    let mut buf = [0u8; 24];
    let mut pos = buf.len();
    let mut n = number.unsigned_abs();
    if n == 0 {
        pos -= 1;
        buf[pos] = b'0';
    } else {
        while n > 0 {
            pos -= 1;
            buf[pos] = b'0' + (n % 10) as u8;
            n /= 10;
        }
    }
    pos -= 1;
    buf[pos] = b'#';
    let s = std::str::from_utf8(&buf[pos..]).unwrap_or("");
    s.contains(needle_lower)
}

impl PrFilter {
    pub fn matches(&self, pr: &PR) -> bool {
        if !self.repo.is_empty() && !eq_ignore_case(&pr.repository.name, &self.repo) {
            return false;
        }
        if !self.author.is_empty() && !contains_ignore_case(pr.author_login(), &self.author) {
            return false;
        }
        if !self.reviewer.is_empty() {
            let mut matched = false;
            for node in &pr.review_requests.nodes {
                if let Some(rr) = &node.requested_reviewer {
                    let name = if !rr.login.is_empty() {
                        rr.login.as_str()
                    } else {
                        rr.name.as_str()
                    };
                    if !name.is_empty() && contains_ignore_case(name, &self.reviewer) {
                        matched = true;
                        break;
                    }
                }
            }
            if !matched {
                // Fallback if multi-reviewer query spans comma separator
                let requested = get_requested_reviewer_names(pr);
                if requested.is_empty() || !contains_ignore_case(&requested, &self.reviewer) {
                    return false;
                }
            }
        }
        if !self.status.is_empty() && status_label_for_filter(pr) != self.status {
            return false;
        }
        if !self.text.is_empty() {
            let q = self.text.as_str();
            let direct_hit = contains_ignore_case(&pr.title, q)
                || contains_ignore_case(&pr.repository.name, q)
                || contains_ignore_case(pr.author_login(), q)
                || contains_ignore_case(&pr.head_ref_name, q)
                || contains_ignore_case(status_label_for_filter(pr), q)
                || contains_ignore_case(&pr.repository.owner.login, q)
                || pr_number_matches(pr.number, q)
                || pr.review_requests.nodes.iter().any(|n| {
                    n.requested_reviewer.as_ref().is_some_and(|rr| {
                        let name = if !rr.login.is_empty() {
                            rr.login.as_str()
                        } else {
                            rr.name.as_str()
                        };
                        contains_ignore_case(name, q)
                    })
                })
                || pr
                    .reviews
                    .nodes
                    .iter()
                    .any(|r| r.author.as_ref().is_some_and(|a| contains_ignore_case(&a.login, q)));
            if !direct_hit {
                // Only allocate combined search string if query has spaces (cross-field match)
                if !q.contains(' ') {
                    return false;
                }
                let search_text = format!(
                    "{} {} {} {} {} {} #{} {} {}",
                    pr.repository.name,
                    pr.title,
                    pr.author_login(),
                    pr.head_ref_name,
                    status_label_for_filter(pr),
                    pr.repository.owner.login,
                    pr.number,
                    pr.number,
                    get_all_reviewer_names(pr),
                );
                if !contains_ignore_case(&search_text, q) {
                    return false;
                }
            }
        }
        true
    }
}

/// Holds the user's filter state for the PR list.
#[derive(Clone, Debug, Default)]
pub struct FilterState {
    pub filter_text: String,
    pub status_filter_index: Option<usize>,
    pub author_filter: String,
    pub repos: Vec<String>,
    pub repo_filter_index: Option<usize>,
}

impl FilterState {
    pub fn new(prs: &[PR]) -> Self {
        Self {
            repos: build_repo_list(prs),
            ..Default::default()
        }
    }

    pub fn is_active(&self) -> bool {
        !self.author_filter.is_empty()
            || self.status_filter_index.is_some()
            || !self.filter_text.is_empty()
            || self.repo_filter_index.is_some()
    }

    pub fn clear_all(&mut self) {
        self.author_filter.clear();
        self.status_filter_index = None;
        self.repo_filter_index = None;
        self.filter_text.clear();
    }

    pub fn current_repo(&self) -> Option<&str> {
        self.repo_filter_index
            .and_then(|i| self.repos.get(i))
            .map(String::as_str)
    }

    pub fn sync_repo_list(&mut self, prs: &[PR]) {
        let pinned = self.current_repo().map(str::to_string);
        self.repos = build_repo_list(prs);
        self.repo_filter_index = pinned
            .as_deref()
            .and_then(|p| self.repos.iter().position(|r| r == p));
    }

    pub fn cycle_repo(&mut self, delta: isize) {
        if self.repos.is_empty() {
            return;
        }
        let n = (self.repos.len() + 1) as isize;
        let pos = self
            .repo_filter_index
            .map(|i| i as isize)
            .unwrap_or(self.repos.len() as isize);
        let next = ((pos + delta) % n + n) % n;
        if next as usize == self.repos.len() {
            self.repo_filter_index = None;
        } else {
            self.repo_filter_index = Some(next as usize);
        }
    }

    pub fn cycle_status(&mut self, delta: isize) {
        let n = (STATUS_FILTERS.len() + 1) as isize;
        let pos = self
            .status_filter_index
            .map(|i| i as isize)
            .unwrap_or(STATUS_FILTERS.len() as isize);
        let next = ((pos + delta) % n + n) % n;
        if next as usize == STATUS_FILTERS.len() {
            self.status_filter_index = None;
        } else {
            self.status_filter_index = Some(next as usize);
        }
        if index_of_status(&self.filter_text.to_lowercase()).is_some() {
            self.filter_text.clear();
        }
    }

    pub fn toggle_my_prs(&mut self, current_user: &str) {
        if current_user.is_empty() {
            return;
        }
        let want = format!("!{current_user}");
        if self.author_filter == want {
            self.author_filter.clear();
        } else {
            self.author_filter = want;
        }
    }

    pub fn toggle_my_reviews(&mut self, current_user: &str) {
        if current_user.is_empty() {
            return;
        }
        let want = format!("@{current_user}");
        if self.author_filter == want {
            self.author_filter.clear();
        } else {
            self.author_filter = want;
        }
    }

    /// Resolves filter state into a single constraint set.
    /// Text-box prefixes (`#repo`, `@reviewer`, `!author`) override the equivalent cycled filter.
    pub fn build_filter(&mut self) -> PrFilter {
        let mut f = PrFilter::default();

        if let Some(r) = self.current_repo() {
            f.repo = r.to_lowercase();
        }
        if let Some(i) = self.status_filter_index
            && i < STATUS_FILTERS.len()
        {
            f.status = STATUS_FILTERS[i].to_string();
        }
        if let Some(rest) = self.author_filter.strip_prefix('!') {
            f.author = rest.to_lowercase();
        } else if let Some(rest) = self.author_filter.strip_prefix('@') {
            f.reviewer = rest.to_lowercase();
        }

        let t = self.filter_text.trim().to_lowercase();
        if !t.is_empty() {
            if let Some(rest) = t.strip_prefix('#') {
                f.repo = rest.to_string();
            } else if let Some(rest) = t.strip_prefix('@') {
                f.reviewer = rest.to_string();
            } else if let Some(rest) = t.strip_prefix('!') {
                f.author = rest.to_string();
            } else if let Some(i) = index_of_status(&t) {
                self.status_filter_index = Some(i);
                f.status = STATUS_FILTERS[i].to_string();
            } else {
                f.text = t;
            }
        }
        f
    }

    pub fn apply(&mut self, prs: &[PR]) -> Vec<PR> {
        let f = self.build_filter();
        prs.iter().filter(|pr| f.matches(pr)).cloned().collect()
    }

    pub fn active_labels(&self) -> Vec<String> {
        let mut parts = Vec::new();
        if let Some(repo) = self.current_repo()
            && let Some(idx) = self.repo_filter_index
        {
            parts.push(format!("#{repo} ({}/{})", idx + 1, self.repos.len()));
        }
        if !self.author_filter.is_empty() {
            parts.push(self.author_filter.clone());
        }
        if let Some(i) = self.status_filter_index
            && i < STATUS_FILTERS.len()
        {
            parts.push(STATUS_FILTERS[i].to_string());
        }
        if !self.filter_text.is_empty()
            && index_of_status(&self.filter_text.to_lowercase()).is_none()
            && !self.filter_text.starts_with('#')
        {
            parts.push(self.filter_text.clone());
        } else if self.filter_text.starts_with('#') {
            parts.push(self.filter_text.clone());
        }
        parts
    }
}

pub fn build_repo_list(prs: &[PR]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut repos = Vec::new();
    for pr in prs {
        if !pr.repository.name.is_empty() && seen.insert(pr.repository.name.clone()) {
            repos.push(pr.repository.name.clone());
        }
    }
    repos.sort();
    repos
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Actor, Owner, Repository, RequestedReviewer, ReviewRequest};

    fn test_pr(
        repo: &str,
        author: &str,
        num: i64,
        draft: bool,
        decision: &str,
        reviewers: &[&str],
    ) -> PR {
        let mut pr = PR {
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
                    login: "superultrainc".to_string(),
                },
            },
            ..Default::default()
        };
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

    fn sample() -> (Vec<PR>, FilterState) {
        let prs = vec![
            test_pr("superwhisper-ios", "neil", 1, false, "", &["max"]),
            test_pr("superwhisper-ios", "max", 2, true, "", &[]),
            test_pr("sup", "neil", 3, false, "APPROVED", &["ben"]),
            test_pr("superwhisper-api", "ben", 4, false, "", &["neil"]),
        ];
        let fs = FilterState::new(&prs);
        (prs, fs)
    }

    fn nums(prs: &[PR]) -> Vec<i64> {
        prs.iter().map(|p| p.number).collect()
    }

    #[test]
    fn test_build_repo_list_sorted_unique() {
        let (_, fs) = sample();
        assert_eq!(fs.repos, vec!["sup", "superwhisper-api", "superwhisper-ios"]);
    }

    #[test]
    fn test_repo_cycle_visits_every_repo_then_clears() {
        let (prs, mut fs) = sample();
        fs.cycle_repo(1);
        assert_eq!(nums(&fs.apply(&prs)), vec![3]);
        fs.cycle_repo(1);
        assert_eq!(nums(&fs.apply(&prs)), vec![4]);
        fs.cycle_repo(1);
        assert_eq!(nums(&fs.apply(&prs)), vec![1, 2]);
        fs.cycle_repo(1);
        assert_eq!(fs.repo_filter_index, None);
        assert_eq!(nums(&fs.apply(&prs)), vec![1, 2, 3, 4]);
    }

    #[test]
    fn test_repo_cycle_backwards() {
        let (_, mut fs) = sample();
        fs.cycle_repo(-1);
        assert_eq!(fs.current_repo(), Some("superwhisper-ios"));
        fs.cycle_repo(-1);
        assert_eq!(fs.current_repo(), Some("superwhisper-api"));
    }

    #[test]
    fn test_repo_cycle_noop_without_repos() {
        let mut fs = FilterState::default();
        fs.cycle_repo(1);
        assert_eq!(fs.repo_filter_index, None);
    }

    #[test]
    fn test_hash_prefix_exact_repo() {
        let (prs, mut fs) = sample();
        fs.filter_text = "#superwhisper-ios".into();
        assert_eq!(nums(&fs.apply(&prs)), vec![1, 2]);

        fs.filter_text = "#superwhisper".into();
        assert!(fs.apply(&prs).is_empty());
    }

    #[test]
    fn test_repo_composes_with_author_and_status() {
        let (prs, mut fs) = sample();
        fs.repo_filter_index = Some(2);
        fs.author_filter = "!max".into();
        fs.status_filter_index = index_of_status("draft");
        assert_eq!(nums(&fs.apply(&prs)), vec![2]);

        fs.status_filter_index = index_of_status("approved");
        assert!(fs.apply(&prs).is_empty());
    }

    #[test]
    fn test_author_status_reviewer_alone() {
        let (prs, mut fs) = sample();
        fs.author_filter = "!neil".into();
        assert_eq!(nums(&fs.apply(&prs)), vec![1, 3]);

        let mut fs = FilterState::new(&prs);
        fs.status_filter_index = index_of_status("draft");
        assert_eq!(nums(&fs.apply(&prs)), vec![2]);

        let mut fs = FilterState::new(&prs);
        fs.author_filter = "@neil".into();
        assert_eq!(nums(&fs.apply(&prs)), vec![4]);
    }

    #[test]
    fn test_status_cycle_wraps() {
        let (prs, mut fs) = sample();
        for i in 0..STATUS_FILTERS.len() {
            fs.cycle_status(1);
            assert_eq!(fs.status_filter_index, Some(i));
        }
        fs.cycle_status(1);
        assert_eq!(fs.status_filter_index, None);
        assert_eq!(nums(&fs.apply(&prs)), vec![1, 2, 3, 4]);
    }

    #[test]
    fn test_status_cycle_backwards() {
        let (_, mut fs) = sample();
        fs.cycle_status(-1);
        assert_eq!(fs.status_filter_index, Some(STATUS_FILTERS.len() - 1));
        fs.cycle_status(1);
        assert_eq!(fs.status_filter_index, None);
    }

    #[test]
    fn test_typed_status_name_drives_cycle() {
        let (prs, mut fs) = sample();
        fs.filter_text = "draft".into();
        let got = fs.apply(&prs);
        assert_eq!(fs.status_filter_index, index_of_status("draft"));
        assert_eq!(nums(&got), vec![2]);
    }

    #[test]
    fn test_free_text_searches_all_fields() {
        let (prs, mut fs) = sample();
        fs.filter_text = "superwhisper-api".into();
        assert_eq!(nums(&fs.apply(&prs)), vec![4]);
    }

    #[test]
    fn test_sync_repo_list_keeps_or_clears_pinned() {
        let (_, mut fs) = sample();
        fs.repo_filter_index = Some(2); // superwhisper-ios
        let next_prs = vec![
            test_pr("superwhisper-api", "ben", 4, false, "", &[]),
            test_pr("superwhisper-ios", "neil", 1, false, "", &[]),
        ];
        fs.sync_repo_list(&next_prs);
        assert_eq!(fs.current_repo(), Some("superwhisper-ios"));

        let (_, mut fs2) = sample();
        fs2.repo_filter_index = Some(0); // sup
        fs2.sync_repo_list(&[test_pr("superwhisper-ios", "neil", 1, false, "", &[])]);
        assert_eq!(fs2.repo_filter_index, None);
    }
}
