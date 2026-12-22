//! Drives the whole app: keys and messages in, screen text out.

use std::sync::{MutexGuard, PoisonError};

use serde_json::json;
use sup_core::demo::load_demo;

use super::*;
use crate::term::MouseKind;

/// An app and the lock on the demo's shared state.
struct Session {
    app: App,
    _demo: MutexGuard<'static, ()>,
}

impl std::ops::Deref for Session {
    type Target = App;
    fn deref(&self) -> &App {
        &self.app
    }
}

impl std::ops::DerefMut for Session {
    fn deref_mut(&mut self) -> &mut App {
        &mut self.app
    }
}

/// Keeps anything written to the cache out of the user's own.
fn use_test_cache() {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    let dir = DIR.get_or_init(|| {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/test-cache");
        // SAFETY: set before the tests using it read it; nothing else here sets variables.
        unsafe { std::env::set_var("XDG_CACHE_HOME", &dir) };
        dir
    });
    assert!(github::cache_dir().starts_with(dir));
}

fn session(width: usize, height: usize) -> Session {
    static DEMO: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let lock = DEMO.lock().unwrap_or_else(PoisonError::into_inner);
    use_test_cache();
    demo::reset();
    let mut app = App::new(Config {
        demo: true,
        mine: false,
        orgs: vec![demo::ORG.into()],
        current_user: demo::USER.into(),
        open: None,
    });
    app.update(Msg::Resize(width, height));
    Session { app, _demo: lock }
}

/// The demo, loaded, with the list on screen.
fn demo_list(width: usize, height: usize) -> Session {
    let mut s = session(width, height);
    s.start();
    s.settle();
    s
}

/// The demo with the PR at `index` of its data open.
fn demo_pr(index: usize, width: usize, height: usize) -> Session {
    let mut s = demo_list(width, height);
    s.open_detail(load_demo().prs[index].pr.clone());
    s.settle();
    s
}

/// A list of given rows that is not the demo; its tasks must not run.
fn live(prs: Vec<PR>) -> Session {
    let mut s = session(160, 40);
    s.demo = false;
    s.set_prs(prs);
    s.loading = false;
    s
}

impl App {
    /// Runs everything queued, short timers included, until nothing is left.
    fn settle(&mut self) {
        assert!(self.demo, "tasks outside the demo would reach GitHub");
        for _ in 0..200 {
            let cmds = std::mem::take(&mut self.cmds);
            if cmds.is_empty() {
                return;
            }
            for cmd in cmds {
                match cmd {
                    Cmd::Task(task) => {
                        if let Some(msg) = task() {
                            self.update(msg);
                        }
                    }
                    Cmd::Write(write) => {
                        let msg = write();
                        self.update(msg);
                    }
                    Cmd::After(d, msg) if d < Duration::from_secs(1) => self.update(msg),
                    Cmd::After(..) => {}
                }
            }
        }
        panic!("never settled");
    }

    /// Presses named keys, or types a word when it isn't one.
    fn press(&mut self, keys: &[&str]) {
        const NAMES: [&str; 12] = [
            "esc",
            "enter",
            "tab",
            "shift+tab",
            "up",
            "down",
            "backspace",
            "ctrl+k",
            "ctrl+u",
            "ctrl+d",
            "ctrl+s",
            "home",
        ];
        for k in keys {
            if NAMES.contains(k) {
                self.update(Msg::Key(Key::named(k)));
                continue;
            }
            for c in k.chars() {
                self.update(Msg::Key(Key::typed(c)));
            }
        }
    }

    fn rows(&self) -> Vec<String> {
        let rows = self.view();
        rows.iter().map(|l| ansi::strip(l).into_owned()).collect()
    }

    fn screen(&self) -> String {
        self.rows().join("\n")
    }

    fn click(&mut self, x: usize, y: usize) {
        self.update(Msg::Mouse(Mouse {
            kind: MouseKind::LeftPress,
            x,
            y,
        }));
    }

    #[track_caller]
    fn shows(&self, text: &str) {
        let screen = self.screen();
        assert!(screen.contains(text), "no {text:?} in:\n{screen}");
    }

    #[track_caller]
    fn hides(&self, text: &str) {
        let screen = self.screen();
        assert!(!screen.contains(text), "{text:?} in:\n{screen}");
    }

    fn has(&self, pr: &PR) -> bool {
        self.prs.iter().any(|p| p.same(pr))
    }
}

fn row(repo: &str, author: &str, number: i64, more: serde_json::Value) -> PR {
    let mut v = json!({
        "number": number, "author": {"login": author},
        "repository": {"name": repo, "owner": {"login": "superultrainc"}},
    });
    for (k, x) in more.as_object().unwrap() {
        v[k] = x.clone();
    }
    serde_json::from_value(v).unwrap()
}

fn requested(login: &str) -> serde_json::Value {
    json!({"totalCount": 1, "nodes": [{"requestedReviewer": {"login": login, "name": ""}}]})
}

fn sample_rows() -> Vec<PR> {
    vec![
        row(
            "superwhisper-ios",
            "neil",
            1,
            json!({"reviewRequests": requested("max")}),
        ),
        row("superwhisper-ios", "max", 2, json!({"isDraft": true})),
        row(
            "sup",
            "neil",
            3,
            json!({"reviewDecision": "APPROVED", "reviewRequests": requested("ben")}),
        ),
        row(
            "superwhisper-api",
            "ben",
            4,
            json!({"reviewRequests": requested("neil")}),
        ),
    ]
}

fn numbers(prs: &[PR]) -> Vec<i64> {
    prs.iter().map(|p| p.number).collect()
}

/// The list the golden file was drawn from, 20 rows of varied content.
fn golden_rows(n: i64) -> Vec<PR> {
    (0..n)
        .map(|i| {
            let decision = ["", "APPROVED", "CHANGES_REQUESTED", "REVIEW_REQUIRED"][i as usize % 4];
            let long = " with a rather long title that gets truncated at this width";
            let reviews = if i % 4 == 3 {
                json!({"nodes": [{"state": "COMMENTED"}]})
            } else {
                json!({"nodes": []})
            };
            row(
                &format!("repo-{}", i % 5),
                &format!("author{i}"),
                100 + i,
                json!({
                    "title": format!("Fix thing {i}{}", if i % 3 == 0 { long } else { "" }),
                    "isDraft": i % 7 == 0, "reviewDecision": decision,
                    "headRefName": format!("feature/branch-{i}"),
                    "additions": i * 13, "deletions": i * 7,
                    "reviewRequests": requested("reviewer-with-long-name"), "reviews": reviews,
                }),
            )
        })
        .collect()
}

/// The golden list in its original order, with the cursor on the third row.
fn golden_list(n: i64, width: usize) -> Session {
    let mut s = live(golden_rows(n));
    s.prs = golden_rows(n);
    s.filtered = s.prs.clone();
    s.cursor = 2;
    s.width = width;
    s
}

// --- list ---

#[test]
fn list_matches_the_golden_file() {
    let got = golden_list(20, 160).rows();
    let want = include_str!("../testdata/list_view_stripped.golden");
    let want: Vec<&str> = want.lines().collect();
    for (i, (g, w)) in got.iter().zip(&want).enumerate() {
        assert_eq!(g.trim_end(), w.trim_end(), "line {i}");
    }
    assert_eq!(got.len(), want.len());
}

#[test]
fn list_rows_fit_and_show_every_pr() {
    let s = golden_list(20, 160);
    let rows = s.rows();
    for r in &rows {
        assert!(ansi::width(r) <= 160, "{r:?}");
    }
    for pr in &s.filtered {
        let row = rows
            .iter()
            .find(|r| r.contains(&format!("#{} ", pr.number)))
            .unwrap();
        let title: String = pr.title.chars().take(20).collect();
        assert!(row.contains(title.trim()), "{row:?}");
        assert!(
            row.contains(crate::list::badge(s.row_kind(pr)).0),
            "{row:?}"
        );
    }
}

#[test]
fn narrow_lists_drop_the_branch_and_keep_the_title() {
    let s = golden_list(6, 100);
    let header = &s.rows()[2];
    assert!(
        header.contains("REPO") && !header.contains("BRANCH"),
        "{header:?}"
    );
    s.shows("with a rather long title that gets");
}

#[test]
fn every_screen_size_draws_within_bounds() {
    let mut s = demo_list(120, 40);
    let screens: [&[&str]; 9] = [
        &[],
        &["?"],
        &["ctrl+k"],
        &["m"],
        &["M"],
        &["X"],
        &["enter"],
        &["enter", "r"],
        &["d", "s", "s"],
    ];
    for keys in screens {
        s.press(keys);
        s.settle();
        for (w, h) in [
            (1, 1),
            (8, 3),
            (20, 5),
            (40, 12),
            (80, 24),
            (120, 40),
            (200, 60),
        ] {
            s.update(Msg::Resize(w, h));
            let rows = s.view();
            assert!(
                rows.len() <= h.max(24),
                "{keys:?} at {w}x{h}: {} rows",
                rows.len()
            );
        }
        s.update(Msg::Resize(120, 40));
        s.press(&["esc", "esc", "esc"]);
        s.quitting = false;
    }
}

#[test]
fn a_merge_in_flight_outranks_the_review_state() {
    let mut s = golden_list(3, 160);
    let pr = s.filtered[1].clone();
    s.hides("[Merging]");
    s.merging.insert(pr.key(), pr.number);
    assert_eq!(s.row_kind(&pr), StatusKind::Merging);
    s.shows("[Merging]");
}

#[test]
fn auto_merge_and_the_queue_keep_the_row_merging() {
    for (auto, queued) in [(true, false), (false, true)] {
        let mut s = golden_list(3, 160);
        let pr = s.prs[1].clone();
        s.merging.insert(pr.key(), pr.number);
        let outcome = MergeOutcome {
            delete_ref: None,
            queued,
        };
        let done = Done::Merged {
            method: "SQUASH",
            auto,
            outcome,
        };
        s.update(Msg::Done(pr.clone(), done, Ok(())));
        let row = s.prs.iter().find(|p| p.same(&pr)).unwrap();
        assert_eq!(status_kind(row), StatusKind::Merging);
        assert!(s.merging.is_empty());
    }
}

#[test]
fn requesting_reviewers_changes_the_badge() {
    let mut pr = row("repo", "me", 1, json!({}));
    let who = ["max".to_string(), "org/backend".to_string()];
    assert_eq!(status_kind(&pr), StatusKind::Open);
    picker::change_row_reviewers(&mut pr, &who, &[]);
    assert_eq!(status_kind(&pr), StatusKind::Review);
    picker::change_row_reviewers(&mut pr, &[], &who);
    assert_eq!(status_kind(&pr), StatusKind::Open);
}

#[test]
fn a_row_update_keeps_the_repo_filter() {
    let mut s = live(sample_rows());
    s.press(&["p"]);
    assert_eq!(numbers(&s.filtered), [3]);
    let mut updated = s.prs.iter().find(|p| p.number == 4).unwrap().clone();
    updated.title = "changed".into();
    s.update(Msg::Rows(None, Ok(vec![updated])));
    assert_eq!(numbers(&s.filtered), [3]);
}

#[test]
fn the_cursor_stays_on_its_pr_when_the_list_changes() {
    let mut s = live(sample_rows());
    let at = s.filtered[2].clone();
    s.press(&["jj"]);
    let mut newer = s.filtered[3].clone();
    newer.updated_at = Some(Utc::now());
    s.update(Msg::Rows(None, Ok(vec![newer])));
    assert!(s.current_pr().unwrap().same(&at));
}

#[test]
fn the_cursor_starts_at_the_top_while_results_land() {
    let mut s = live(sample_rows());
    let mut newer = s.filtered[3].clone();
    newer.updated_at = Some(Utc::now());
    s.update(Msg::Rows(None, Ok(vec![newer])));
    assert_eq!(s.cursor, 0);
}

// --- refresh ---

fn stub(pr: &PR, updated: DateTime<Utc>) -> PrStub {
    PrStub {
        number: pr.number,
        updated_at: Some(updated),
        head_ref_oid: pr.head_ref_oid.clone(),
        title: pr.title.clone(),
        head_ref_name: pr.head_ref_name.clone(),
        is_draft: pr.is_draft,
        author: pr.author.clone(),
        repository: pr.repository.clone(),
    }
}

#[test]
fn a_refresh_fetches_only_changed_rows() {
    let now = Utc::now();
    let mut rows = sample_rows();
    for r in &mut rows {
        r.updated_at = Some(now);
    }
    // #1 and #4 unchanged, #2 updated, #3 closed, #9 new.
    let new = row("sup", "max", 9, json!({}));
    let later = now + chrono::TimeDelta::minutes(1);
    let found = vec![
        stub(&rows[0], now),
        stub(&rows[1], later),
        stub(&rows[3], now),
        stub(&new, now),
    ];
    let mut updated = rows[1].clone();
    updated.title = "updated".into();
    updated.updated_at = Some(later);

    let mut s = live(rows);
    s.start_refresh();
    let id = s.refresh_id;
    assert_eq!(s.pending_discover, 3); // the org, user:@me and author:@me
    s.update(Msg::Discovered(id, Ok(vec![])));
    s.update(Msg::Discovered(id, Ok(vec![])));
    assert_eq!(s.prs.len(), 4, "nothing goes until every search is in");
    s.update(Msg::Discovered(id, Ok(found)));

    let find = |s: &App, n| s.prs.iter().find(|p| p.number == n).cloned();
    assert!(find(&s, 3).is_none());
    assert_eq!(status_kind(&find(&s, 9).unwrap()), StatusKind::Pending);
    assert_eq!(s.pending_rows, 1, "one batch for the two changed PRs");

    s.update(Msg::Rows(Some(id), Ok(vec![updated, new])));
    assert!(!s.refreshing && s.last_refresh.is_some());
    assert!(!find(&s, 9).unwrap().partial);
    assert_eq!(find(&s, 2).unwrap().title, "updated");
}

#[test]
fn a_failed_search_prunes_nothing() {
    let mut s = live(sample_rows());
    s.start_refresh();
    let id = s.refresh_id;
    let first = stub(&s.prs[0], Utc::now());
    s.update(Msg::Discovered(id, Ok(vec![first])));
    s.update(Msg::Discovered(id, Err("boom".into())));
    s.update(Msg::Discovered(id, Ok(vec![])));
    assert_eq!(s.prs.len(), 4);
}

#[test]
fn an_empty_list_shows_why_it_failed() {
    let mut s = live(vec![]);
    s.start_refresh();
    for _ in 0..s.pending_discover {
        let id = s.refresh_id;
        s.update(Msg::Discovered(id, Err("API rate limit exceeded".into())));
    }
    s.shows("Error: API rate limit exceeded");
    s.shows("Press R to retry");
}

// --- cache and warming ---

fn cached_pr() -> (Session, PR) {
    let mut rows = sample_rows();
    rows[0].updated_at = Some(Utc::now());
    rows[0].head_ref_oid = "head".into();
    let pr = rows[0].clone();
    (live(rows), pr)
}

fn detail_msg(pr: &PR, body: &str) -> Fetched<DetailData> {
    let detail: PrDetail = serde_json::from_value(json!({
        "title": pr.title, "state": "OPEN", "body": body, "updatedAt": pr.updated_at,
    }))
    .unwrap();
    Fetched {
        key: pr.key(),
        result: Ok(DetailData {
            detail: Arc::new(detail),
            raw: Arc::from(&b"{}"[..]),
            fp: 1,
        }),
    }
}

#[test]
fn warming_skips_fresh_prs_and_starts_at_the_cursor() {
    let now = Utc::now();
    let mut rows = sample_rows();
    for r in &mut rows {
        r.updated_at = Some(now);
        r.head_ref_oid = "head".into();
    }
    let mut s = live(rows);
    let fresh = s.prs[3].clone();
    let e = s.entry(&fresh.key());
    e.detail = Some(Arc::new(
        serde_json::from_value(json!({"updatedAt": now})).unwrap(),
    ));
    e.head = "head".into();
    s.enqueue_warm();
    assert_eq!((s.warm_in_flight, s.warm_queue.len()), (3, 0));

    s.warm_in_flight = WARM_CONCURRENCY;
    s.cursor = 1;
    s.enqueue_warm();
    assert_eq!(s.warm_queue.len(), 4);
    assert_eq!(s.warm_queue[0].number, s.filtered[1].number);
}

#[test]
fn warming_needs_follow_the_pr() {
    let now = Utc::now();
    let mut pr = row("sup", "neil", 1, json!({"headRefOid": "abc"}));
    pr.updated_at = Some(now);
    let held = |updated, head: &str| Held {
        updated: Some(updated),
        head: head.into(),
    };
    assert_eq!(held(now, "abc").needs(&pr), (false, false));
    let old = now - chrono::TimeDelta::minutes(1);
    assert_eq!(held(old, "old").needs(&pr), (true, true));
}

#[test]
fn a_warm_in_flight_blocks_duplicate_fetches() {
    let (mut s, pr) = cached_pr();
    s.warm_queue = VecDeque::from([pr.clone()]);
    s.pump_warm();
    s.cmds.clear();
    s.fetch_missing(&pr);
    assert!(s.cmds.is_empty());
}

#[test]
fn warming_leaves_images_for_when_the_pr_opens() {
    let (mut s, pr) = cached_pr();
    let url = "https://github.com/user-attachments/assets/warm-test";
    let f = detail_msg(&pr, &format!("![shot]({url})"));
    let detail = f.result.as_ref().ok().unwrap().detail.clone();
    s.warm_in_flight = 1;
    s.update(Msg::Warm(Box::new(WarmDone {
        pr,
        disk: None,
        detail: Some(f),
        patch: None,
    })));
    assert!(matches!(images::status(url), images::Status::Missing));
    assert_eq!(images::queue(&detail, false).len(), 1);
}

#[test]
fn opening_parses_a_cached_patch() {
    let (mut s, pr) = cached_pr();
    let patch: Arc<str> = load_demo().prs[1].patch.as_str().into();
    let e = s.entry(&pr.key());
    e.patch = Some(patch.clone());
    e.head = "head".into();
    s.open_detail(pr.clone());
    let v = s.detail.as_ref().unwrap();
    assert!(v.diff.is_none() && v.diff_loading);
    assert!(s.entry(&pr.key()).parsing);
    let files = parse(&patch);
    s.update(Msg::PatchParsed(pr.key(), patch, files));
    let v = s.detail.as_ref().unwrap();
    assert_eq!(v.diff.as_ref().unwrap().len(), 3);
    assert!(!v.diff_loading);
}

#[test]
fn a_warm_that_brings_no_diff_still_ends_the_loading() {
    let (mut s, pr) = cached_pr();
    s.warm_queue = VecDeque::from([pr.clone()]);
    s.pump_warm();
    s.open_detail(pr.clone());
    s.cmds.clear();
    s.update(Msg::Warm(Box::new(WarmDone {
        pr: pr.clone(),
        disk: None,
        detail: None,
        patch: None,
    })));
    // Nothing came, so the view asks for both itself.
    assert_eq!(
        s.cmds.iter().filter(|c| matches!(c, Cmd::Task(_))).count(),
        2
    );
    let gone = |key| Fetched {
        key,
        result: Err("offline".to_string()),
    };
    s.update(Msg::Patch(gone(pr.key())));
    let v = s.detail.as_ref().unwrap();
    assert!(!v.diff_loading && v.diff_err.is_some());
}

#[test]
fn a_failed_preview_stops_spinning() {
    let (mut s, pr) = cached_pr();
    s.press(&[" "]);
    assert!(s.busy());
    let shown = s.preview.as_ref().unwrap().pr.key();
    assert_eq!(shown, pr.key());
    s.update(Msg::Detail(Fetched {
        key: shown,
        result: Err("offline".into()),
    }));
    s.shows("offline");
    assert!(!s.busy());
}

#[test]
fn a_failed_reload_keeps_the_page() {
    let (mut s, pr) = cached_pr();
    s.open_detail(pr.clone());
    s.update(Msg::Detail(detail_msg(&pr, "the description")));
    let failed = Fetched {
        key: pr.key(),
        result: Err("offline".into()),
    };
    s.update(Msg::Detail(failed));
    s.shows("the description");
    s.shows("Reload failed: offline");
}

// --- PR view ---

#[test]
fn search_steps_through_matches_and_escapes_in_order() {
    let mut s = demo_pr(1, 120, 30);
    s.press(&["2", "/", "tap", "enter"]);
    s.shows(" /tap  1/");
    s.shows("▶");
    s.press(&["n"]);
    s.shows(" /tap  2/");
    s.press(&["N"]);
    s.shows(" /tap  1/");
    s.press(&["esc"]);
    assert!(s.detail.is_some());
    s.hides(" /tap");
    s.press(&["esc"]);
    assert!(s.detail.is_none());
}

#[test]
fn help_swallows_keys_and_scrolls_when_it_does_not_fit() {
    let mut s = demo_pr(1, 120, 40);
    s.press(&["?"]);
    s.shows("Collapse / expand file");
    s.press(&["j", "esc"]);
    let v = s.detail.as_mut().unwrap();
    assert_eq!(v.pane().scroll, 0);

    s.update(Msg::Resize(80, 24));
    s.press(&["?"]);
    s.hides("Clear search");
    s.press(&[&"j".repeat(60)]);
    s.shows("Clear search");
    s.shows("esc to close");
}

#[test]
fn clicking_a_tab_selects_it() {
    let mut s = demo_pr(1, 170, 40);
    let names = ["Conversation", "Files changed", "Commits", "Checks"];
    for (tab, name) in Tab::ALL.into_iter().zip(names) {
        let row = s.rows()[2].clone();
        let x = row.find(name).unwrap();
        s.click(x + 1, 2);
        assert_eq!(s.detail.as_ref().unwrap().tab, tab);
    }
}

#[test]
fn clicking_the_tree_shows_the_file() {
    let mut s = demo_pr(1, 170, 40);
    s.press(&["2"]);
    let files = s.detail.as_ref().unwrap().diff.clone().unwrap();
    for f in files.iter() {
        let name = f.path().rsplit('/').next().unwrap();
        let y = (4..40).find(|&y| {
            s.rows()[y]
                .chars()
                .take(40)
                .collect::<String>()
                .contains(name)
        });
        s.click(5, y.unwrap());
        let top = &s.rows()[4..7].join("\n");
        assert!(top.contains(f.path()), "{name} not at the top:\n{top}");
    }
}

#[test]
fn the_diff_is_drawn_only_when_shown() {
    let mut s = demo_pr(1, 170, 40);
    let lines = |s: &App| {
        s.detail.as_ref().unwrap().panes[Tab::Files as usize]
            .lines
            .len()
    };
    assert_eq!(lines(&s), 0);
    s.press(&["2"]);
    assert!(lines(&s) > 0);
}

#[test]
fn diff_rows_fit_the_card() {
    let _s = session(100, 30);
    let e = &load_demo().prs[1];
    let files = parse(&e.patch);
    for width in [60, 100, 181] {
        for (split, wrap) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut r = crate::diffview::DiffRenderer::new(width - 2, split, wrap);
            r.threads = &e.detail.review_threads.nodes;
            r.render(&files);
            for l in r.lines.iter().filter(|l| !l.is_empty()) {
                assert_eq!(
                    ansi::width(l),
                    width - 1,
                    "{split} {wrap}: {:?}",
                    ansi::strip(l)
                );
            }
            assert_eq!(r.thread_marks.len(), 1);
        }
    }
}

#[test]
fn control_characters_never_reach_the_screen() {
    let (mut s, pr) = cached_pr();
    s.open_detail(pr.clone());
    let evil = "a\u{1b}]0;pwned\u{7}b\u{9b}31mc";
    let patch: Arc<str> =
        format!("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+{evil}\n").into();
    let files = parse(&patch);
    let e = s.entry(&pr.key());
    e.patch = Some(patch.clone());
    s.update(Msg::PatchParsed(pr.key(), patch, files));
    s.press(&["2"]);
    s.shows("a]0;pwnedb31mc");
    let raw = s.view().join("");
    assert!(!raw.contains("\u{1b}]") && !raw.contains('\u{7}') && !raw.contains('\u{9b}'));
}

#[test]
fn the_gallery_steps_through_images() {
    let mut s = demo_pr(1, 120, 30);
    let v = s.detail.as_mut().unwrap();
    let mut d = (*v.detail.clone().unwrap()).clone();
    d.body = "![m](demo:memory) and ![s](demo:stats)\n\nagain ![m](demo:memory)".into();
    v.apply_detail(Arc::new(d));
    s.press(&["i"]);
    s.settle();
    s.shows("Image 1 of ");
    let raw = s.view().join("\n");
    assert!(raw.contains('▀'));
    assert_eq!(s.view().len(), 30);
    s.press(&["h"]);
    let total = s.rows()[0].split(" of ").nth(1).unwrap()[..1].to_string();
    s.shows(&format!("Image {total} of {total}"));
    s.press(&["esc"]);
    assert!(s.gallery.is_none() && s.detail.is_some());
}

// --- preview ---

#[test]
fn the_preview_follows_the_cursor() {
    let mut s = demo_list(150, 30);
    s.press(&[" "]);
    s.settle();
    s.shows("Conversation");
    s.hides("BRANCH");
    s.press(&["ctrl+d"]);
    assert!(s.preview.as_mut().unwrap().pane().scroll > 0);
    s.press(&["j"]);
    s.settle();
    let want = s.filtered[1].clone();
    let v = s.preview.as_mut().unwrap();
    assert!(v.pr.same(&want));
    assert_eq!(v.pane().scroll, 0);
    // Typed filters would swallow the preview's keys.
    s.press(&["/"]);
    assert!(!s.filter_mode);
    s.press(&[" "]);
    s.hides("Conversation");
    s.press(&["/"]);
    assert!(s.filter_mode);
}

#[test]
fn narrow_terminals_keep_the_full_list() {
    let mut s = demo_list(90, 30);
    s.press(&[" "]);
    assert!(!s.preview_active());
    s.shows("The preview needs 100 columns");
}

#[test]
fn every_demo_pr_opens_complete() {
    let mut s = demo_list(150, 30);
    s.press(&[" "]);
    assert!(s.filtered.len() >= 40);
    for _ in 0..s.filtered.len() {
        s.settle();
        s.hides("Loading");
        s.press(&["j"]);
    }
}

#[test]
fn long_titles_wrap_in_the_preview() {
    let mut s = demo_list(120, 30);
    s.press(&[" "]);
    s.settle();
    let v = s.preview.as_mut().unwrap();
    let mut d = (*v.detail.clone().unwrap()).clone();
    d.title =
        "Unload idle local models after ten minutes and reload them on the next hotkey".into();
    v.detail = Some(Arc::new(d));
    assert_eq!(v.header_height(), 5);
    s.shows("Unload idle local models");
    s.shows("hotkey");
    let rows = s.view();
    assert_eq!(rows.len(), 30);
    for r in rows {
        assert!(ansi::width(&r) <= 120, "{:?}", ansi::strip(&r));
    }
}

#[test]
fn resizing_a_scrolled_preview_keeps_text_on_screen() {
    let mut s = demo_list(100, 30);
    s.press(&[" "]);
    s.settle();
    let v = s.preview.as_mut().unwrap();
    let mut d = (*v.detail.clone().unwrap()).clone();
    d.body = "word ".repeat(4000);
    v.apply_detail(Arc::new(d));
    v.pane().scroll = v.pane().lines.len() - 5;
    s.update(Msg::Resize(250, 30));
    assert_eq!(s.view().len(), 30);
}

// --- palette and inputs ---

#[test]
fn the_palette_runs_what_it_narrows_to() {
    let mut s = demo_pr(1, 120, 40);
    s.press(&["2", "ctrl+k"]);
    s.settle();
    s.shows("Edit reviewers");
    s.press(&["wrap"]);
    s.shows("1 command");
    s.shows("Toggle line wrap");
    s.press(&["enter"]);
    assert!(s.palette.is_none());
}

#[test]
fn the_palette_sorts_and_reverses() {
    let mut s = golden_list(6, 160);
    s.press(&["ctrl+k", "sort by repo"]);
    s.palette.as_mut().unwrap().step();
    s.press(&["enter"]);
    s.shows("REPO ↓");
    s.press(&["ctrl+k", "sort by repo", "enter"]);
    s.shows("REPO ↑");
}

#[test]
fn the_palette_jumps_to_a_repo_and_back() {
    let mut s = live(sample_rows());
    s.press(&["ctrl+k", "ios", "enter"]);
    assert_eq!(numbers(&s.filtered), [1, 2]);
    s.press(&["ctrl+k", "all repos", "enter"]);
    assert_eq!(s.filtered.len(), 4);
}

#[test]
fn checkout_is_only_in_the_palette_and_quits() {
    let mut s = demo_list(120, 40);
    let first = s.filtered[0].clone();
    s.press(&["enter"]);
    assert!(s.detail.is_some() && !s.quitting);
    s.press(&["esc", "ctrl+k", "checkout", "enter"]);
    assert!(s.quitting && s.checkout.as_ref().unwrap().same(&first));
}

#[test]
fn ctrl_u_clears_and_space_types() {
    let mut s = demo_list(120, 40);
    s.press(&["/", "a b"]);
    assert_eq!(s.filter.filter_text, "a b");
    s.press(&["ctrl+u"]);
    assert!(s.filter_mode && s.filter.filter_text.is_empty());
    s.press(&["esc", "ctrl+k", "open in"]);
    s.settle();
    s.shows("❯ open in");
    s.press(&["ctrl+u"]);
    s.shows("Search commands…");
    s.press(&["esc", "enter", "/", "zz", "ctrl+u"]);
    s.shows(" /█");
}

#[test]
fn pasted_text_fills_inputs_and_never_acts() {
    let mut s = demo_list(120, 40);
    s.update(Msg::Key(Key::paste("q")));
    assert!(!s.quitting);
    s.press(&["/"]);
    s.update(Msg::Key(Key::paste("fix\nme")));
    assert_eq!(s.filter.filter_text, "fix me");
}

// --- actions ---

#[test]
fn escape_closes_a_confirm_before_the_filter() {
    let mut s = demo_list(120, 40);
    s.filter.filter_text = "fix".into();
    for key in ["esc", "q", "n"] {
        s.press(&["A"]);
        assert!(s.confirm.is_some());
        s.press(&[key]);
        assert!(s.confirm.is_none() && !s.quitting);
        assert_eq!(s.filter.filter_text, "fix");
    }
}

#[test]
fn approving_needs_a_yes_and_sticks() {
    let mut s = demo_list(150, 30);
    let at = s
        .filtered
        .iter()
        .position(|p| status_kind(p) == StatusKind::Review)
        .unwrap();
    s.press(&[&"j".repeat(at), " "]);
    s.settle();
    let pr = s.current_pr().unwrap().clone();
    s.press(&["A", "j"]);
    s.shows(&format!("Approve PR #{}?", pr.number));
    s.press(&["y"]);
    s.shows(&format!("✓ Approved PR #{}", pr.number));
    s.settle();
    let now = s.prs.iter().find(|p| p.same(&pr)).unwrap();
    assert_eq!(status_kind(now), StatusKind::Approved);
    let shown = s.preview.as_ref().unwrap().detail.as_ref().unwrap();
    assert_eq!(shown.review_decision.as_deref(), Some("APPROVED"));
    s.press(&["R"]);
    s.settle();
    let now = s.prs.iter().find(|p| p.same(&pr)).unwrap();
    assert_eq!(status_kind(now), StatusKind::Approved);
}

#[test]
fn closing_removes_the_row_for_good() {
    let mut s = demo_pr(2, 120, 30);
    let pr = s.current_pr().unwrap().clone();
    s.press(&["X"]);
    s.shows(&format!("Close PR #{}?", pr.number));
    s.press(&["y"]);
    s.settle();
    assert!(!s.has(&pr));
    assert_eq!(s.status, format!("✓ Closed #{}", pr.number));
    s.press(&["esc", "R"]);
    s.settle();
    assert!(!s.has(&pr));
}

#[test]
fn w_converts_to_draft_and_back() {
    let mut s = demo_pr(2, 120, 30);
    let pr = s.current_pr().unwrap().clone();
    let is_draft = |s: &App| {
        assert_eq!(
            s.prs.iter().find(|p| p.same(&pr)).unwrap().is_draft,
            s.detail.as_ref().unwrap().pr.is_draft
        );
        s.detail.as_ref().unwrap().pr.is_draft
    };
    s.press(&["W"]);
    s.shows("to draft?");
    s.press(&["y"]);
    s.settle();
    assert!(is_draft(&s) && s.status.starts_with("✓ Converted"));
    s.press(&["W"]);
    s.shows("ready for review?");
    s.press(&["enter"]);
    s.settle();
    assert!(!is_draft(&s) && s.status.starts_with("✓ Marked"));
}

#[test]
fn merging_runs_behind_the_list() {
    let mut s = demo_list(120, 40);
    let pr = s.filtered[0].clone();
    s.press(&["m"]);
    s.settle();
    s.shows("Merge PR #");
    assert!(s.detail.is_none());
    s.press(&["esc"]);
    assert!(s.merge.is_none());
    s.press(&["m"]);
    s.settle();
    s.press(&["y"]);
    s.shows(&format!("Merging #{}", pr.number));
    s.press(&["j"]);
    assert_eq!(s.cursor, 1, "the list still works");
    s.settle();
    assert!(s.merging.is_empty() && !s.has(&pr));
    assert!(s.status.starts_with("✓ Merged"), "{}", s.status);
}

#[test]
fn a_rejected_merge_keeps_the_row() {
    let mut s = golden_list(3, 160);
    let pr = s.prs[1].clone();
    s.merging.insert(pr.key(), pr.number);
    let done = Done::Merged {
        method: "SQUASH",
        auto: false,
        outcome: MergeOutcome {
            delete_ref: None,
            queued: false,
        },
    };
    s.update(Msg::Done(
        pr.clone(),
        done,
        Err("Head branch was modified".into()),
    ));
    assert!(s.has(&pr) && s.merging.is_empty());
    s.shows("Head branch was modified");
}

#[test]
fn a_rejected_review_keeps_its_text() {
    let mut s = live(sample_rows());
    let pr = s.prs[0].clone();
    let text = "please rename this";
    let why = "Can not request changes on your own pull request";
    s.update(Msg::Reviewed(
        "request-changes",
        pr.clone(),
        text.into(),
        Err(why.into()),
    ));
    let path = github::cache_dir().join("last-review.md");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    assert!(s.status.contains(why) && s.status.contains(path.to_str().unwrap()));
    s.open_comment("request-changes", pr);
    assert_eq!(s.comment.as_ref().unwrap().text(), text);
}

#[test]
fn writes_are_counted_until_they_finish() {
    let mut s = demo_list(120, 40);
    s.press(&["A", "y"]);
    assert_eq!(s.writes, 1, "quitting now has to wait");
    s.settle();
    assert_eq!(s.writes, 0);
    s.press(&["m"]);
    s.settle();
    s.press(&["y"]);
    assert_eq!(s.writes, 1);
    s.settle();
    assert_eq!(s.writes, 0);
}

#[test]
fn errors_are_one_plain_line() {
    let e = text_err::<()>(Err(anyhow::anyhow!("a\u{1b}]0;x\u{7}\n  b"))).unwrap_err();
    assert_eq!(e, "a]0;x b");
}

#[test]
fn checkout_takes_the_pr_the_palette_opened_on() {
    let mut s = live(sample_rows());
    let first = s.filtered[0].clone();
    s.press(&["ctrl+k", "checkout"]);
    s.prs.retain(|p| !p.same(&first));
    s.refilter();
    s.press(&["enter"]);
    assert!(s.checkout.as_ref().unwrap().same(&first));
}

// --- comments and reviewers ---

fn person(id: &str, name: &str) -> ReviewerCandidate {
    ReviewerCandidate {
        id: id.into(),
        name: name.into(),
        team: id.contains('/'),
        suggested: false,
    }
}

#[test]
fn comments_complete_mentions() {
    let mut s = live(sample_rows());
    let pr = s.prs[0].clone();
    s.open_comment("comment", pr);
    let people = vec![
        person("zed", "Zed"),
        person("mike", "Mike Chen"),
        person("mia", ""),
    ];
    let c = s.comment.as_mut().unwrap();
    c.set_people(people, None, "");
    let text = |s: &App| s.comment.as_ref().unwrap().text();
    s.press(&["hi @mi"]);
    s.shows("Comment on PR");
    s.shows("Mike Chen");
    s.press(&["down", "tab"]);
    assert_eq!(text(&s), "hi @mia ");
    // Emails aren't mentions, so tab has nothing to complete.
    s.press(&["a@m", "tab"]);
    assert!(text(&s).starts_with("hi @mia a@m") && !text(&s).contains("mike"));
}

#[test]
fn escape_keeps_a_comment_as_a_draft() {
    let mut s = demo_list(100, 40);
    s.press(&["M", "draft", "enter", "two", "esc"]);
    assert!(s.comment.is_none());
    s.press(&["M"]);
    let text = |s: &App| s.comment.as_ref().unwrap().text();
    assert_eq!(text(&s), "draft\ntwo");
    s.press(&["up", "!"]);
    assert_eq!(text(&s), "dra!ft\ntwo", "up keeps the column");
}

fn with_picker(ids: &[&str]) -> Session {
    let (mut s, pr) = cached_pr();
    s.open_detail(pr.clone());
    s.update(Msg::Detail(detail_msg(&pr, "")));
    let people = ids.iter().map(|id| person(id, "")).collect();
    let v = s.detail.as_mut().unwrap();
    v.picker = Some(ReviewerPicker::new(&PR::default(), None, people));
    s
}

fn asked(s: &App) -> Vec<String> {
    let v = s.detail.as_ref().unwrap();
    picker::requested_names(&PR::default(), v.detail.as_deref())
}

#[test]
fn enter_requests_the_highlighted_person() {
    let mut s = with_picker(&["ben", "max"]);
    s.press(&["down", "enter"]);
    assert!(s.detail.as_ref().unwrap().picker.is_none());
    assert_eq!(s.status, "✓ Reviewers: requested max");
    assert_eq!(asked(&s), ["max"]);
}

#[test]
fn enter_saves_only_who_was_toggled() {
    let mut s = with_picker(&["ana", "ben", "max"]);
    s.press(&["tab", "down", "tab", "down", "enter"]);
    assert_eq!(s.status, "✓ Reviewers: requested ana, ben");
    assert_eq!(asked(&s), ["ana", "ben"]);
}

#[test]
fn enter_on_someone_already_asked_just_closes() {
    let mut s = with_picker(&["max"]);
    s.press(&["enter"]);
    let v = s.detail.as_mut().unwrap();
    let pr = PR::default();
    v.picker = Some(ReviewerPicker::new(
        &pr,
        v.detail.as_deref(),
        vec![person("max", "")],
    ));
    s.status.clear();
    s.press(&["enter"]);
    assert!(s.detail.as_ref().unwrap().picker.is_none());
    assert_eq!(s.status, "");
}

#[test]
fn the_picker_starts_from_cached_people() {
    let pr = row("web", "me", 1, json!({}));
    assert!(ReviewerPicker::new(&pr, None, vec![]).loading);
    let cached = vec![
        person("max", "Max"),
        person("me", ""),
        person("acme/web", ""),
    ];
    let (mut s, open) = cached_pr();
    s.open_detail(open);
    let p = ReviewerPicker::new(&pr, None, cached);
    assert!(!p.loading && p.stale);
    s.detail.as_mut().unwrap().picker = Some(p);
    s.shows("max");
    s.shows("acme/web");
    s.hides("[ ] me ");
}

#[test]
fn the_picker_knows_requested_teams_before_the_pr_loads() {
    let asked = json!({"reviewRequests": {"nodes": [
        {"requestedReviewer": {"name": "Core Platform", "slug": "core-platform"}},
        {"requestedReviewer": {"login": "max"}},
    ]}});
    let ids = crate::picker::requested_ids(&row("web", "me", 1, asked), None);
    assert_eq!(Vec::from_iter(ids), ["max", "superultrainc/core-platform"]);
}

#[test]
fn a_shorter_list_of_people_keeps_the_cursor_on_someone() {
    let pr = row("web", "me", 1, json!({}));
    let (mut s, open) = cached_pr();
    s.open_detail(open);
    let people = ["ana", "ben", "max"].map(|n| person(n, "")).to_vec();
    s.detail.as_mut().unwrap().picker = Some(ReviewerPicker::new(&pr, None, people));
    s.press(&["down", "down"]);
    let p = s.detail.as_mut().unwrap().picker.as_mut().unwrap();
    p.set_candidates(vec![person("ana", "")], "me", &Default::default());
    s.press(&["enter"]);
    assert_eq!(s.status, "✓ Reviewers: requested ana");
}

#[test]
fn the_merge_dialog_says_why_the_pr_did_not_load() {
    let (mut s, _) = cached_pr();
    let pr = row("web", "me", 77, json!({}));
    s.merge = Some(MergeDialog::new(pr.clone()));
    s.shows("Loading PR...");
    s.update(Msg::Detail(Fetched {
        key: pr.key(),
        result: Err("no network".into()),
    }));
    s.shows("Error: no network");
}
