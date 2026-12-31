//! Real GitHub, read-only: `SUP_LIVE=owner/repo#number cargo test -p sup-coffee --test live`.
//! Uses this Mac's `gh` login with a cache of its own. Does nothing without `SUP_LIVE`.
//!
//! `SUP_WRITES=owner/sup-write-test` merges, approves, comments and closes there instead. It needs three PRs from
//! another author, titled "Test squash", "Test merge" and "Test close", each with a review thread.

use std::time::{Duration, Instant};

use coffee::{Cx, Driver, Entity};
use sup_coffee::app::{Launch, SupApp};

thread_local! {
    static APP: std::cell::RefCell<Option<Entity<SupApp>>> = const { std::cell::RefCell::new(None) };
}

fn wait(d: &mut Driver, what: &str, ok: impl Fn(&SupApp) -> bool) {
    let app = APP.with_borrow(|a| *a).unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(60) {
        d.settle();
        let a = app.read(d.cx());
        assert!(a.error.is_none(), "{what}: {:?}", a.error);
        if ok(a) {
            return println!("{what}: {} ms", start.elapsed().as_millis());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("never happened: {what}");
}

fn shot(d: &mut Driver, name: &str) {
    if let Some(dir) = std::env::var_os("SUP_SHOTS") {
        d.settle();
        d.shot(std::path::Path::new(&dir).join(name).to_str().unwrap());
    }
}

fn main() {
    let writes = std::env::var("SUP_WRITES").ok();
    let Some(pr) = writes.clone().or(std::env::var("SUP_LIVE").ok()) else {
        return println!("skipped: SUP_LIVE is not set");
    };
    if let Some(repo) = &writes {
        assert!(repo.ends_with("/sup-write-test"), "{repo} isn't throwaway");
    }
    let link = format!("sup://github.com/{}/files", pr.replace('#', "/pull/"));
    let tmp = tempfile::tempdir().unwrap();
    // In the environment, so the app doesn't write a copy into its cache.
    let token = std::process::Command::new("gh")
        .args(["auth", "token"])
        .output()
        .expect("gh is installed")
        .stdout;
    // SAFETY: nothing else is running yet.
    unsafe {
        std::env::set_var("GH_TOKEN", String::from_utf8(token).unwrap().trim());
        // `SUP_LIVE_CACHE` keeps what was fetched, for compare_desktop.py big.
        std::env::set_var(
            "XDG_CACHE_HOME",
            std::env::var_os("SUP_LIVE_CACHE").unwrap_or(tmp.path().into()),
        );
        std::env::set_var("SUP_MATERIAL", "opaque");
        std::env::set_var("SUP_THEME", "cinder-peak");
        if std::env::var_os("SUP_ORG").is_none() {
            std::env::set_var("SUP_ORG", pr.split('/').next().unwrap());
        }
    }
    sup_coffee::widgets::STILL.store(true, std::sync::atomic::Ordering::Relaxed);
    coffee::run_test(
        |cx| APP.set(Some(sup_coffee::open(Launch::default(), 1360.0, 860.0, cx))),
        move |cx| {
            match &writes {
                Some(repo) => write(cx, repo),
                None => live(cx, &link),
            }
            // `run_test` ends the process, so nothing else would delete it.
            drop(tmp);
        },
    )
}

/// What GitHub says, not the app.
fn gh(path: &str, jq: &str) -> String {
    let out = std::process::Command::new("gh")
        .args(["api", path, "-q", jq])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn is(path: &str, jq: &str, want: &str) {
    let start = Instant::now();
    loop {
        let got = gh(path, jq);
        if got == want {
            return println!("  GitHub agrees: {jq} = {want}");
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{path} {jq}: {got:?}, not {want:?}"
        );
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn said(d: &mut Driver, s: &str) {
    wait(d, s, |a| {
        let now = a.status.as_deref().unwrap_or_default();
        assert!(!now.starts_with("Error"), "{s}: {now}");
        now.contains(s)
    });
}

fn write(cx: &mut Cx, repo: &str) {
    let mut d = cx.driver(cx.windows()[0]);
    let app = APP.with_borrow(|a| *a).unwrap();
    let open = |d: &mut Driver, kind: &str| -> u64 {
        let jq = format!("[.[]|select(.title|startswith(\"Test {kind}\"))][0].number");
        let n = gh(&format!("repos/{repo}/pulls?state=open"), &jq);
        let link = format!("sup://github.com/{repo}/pull/{n}/files");
        let link = sup_coffee::url_handler::parse_github_link(&link).expect("an open test PR");
        app.update(d.cx(), |a, cx| a.open_link(link, cx));
        let n = n.parse().unwrap();
        wait(d, &format!("PR #{n} and its diff"), |a| {
            a.open().is_some_and(|v| {
                v.pr.number as u64 == n && v.detail.is_some() && !v.diff.files.is_empty()
            })
        });
        n
    };
    let thread = |a: &SupApp| {
        let t = a.open()?.detail.as_ref()?.review_threads.nodes.first()?;
        Some((
            sup_coffee::diff::thread_key(t),
            t.is_resolved,
            t.comments.nodes.len(),
        ))
    };

    let n = open(&mut d, "squash");
    let (pull, issue) = (
        format!("repos/{repo}/pulls/{n}"),
        format!("repos/{repo}/issues/{n}"),
    );
    let (key, ..) = thread(app.read(d.cx())).expect("a review thread");
    let field = format!("reply:{key}");
    d.key("n");
    d.settle();
    d.type_into(&field, "A \"quoted\" reply\\n");
    d.key("cmd-enter");
    said(&mut d, "Replied on PR #");
    is(
        &format!("{pull}/comments"),
        ".[-1].body",
        "A \"quoted\" reply\\n",
    );
    d.key("escape");
    for on in [true, false] {
        let act = sup_coffee::app::Act::Resolve(key.clone(), on);
        app.update(d.cx(), |a, cx| a.run(act, cx));
        wait(&mut d, "resolving", |a| {
            thread(a).is_some_and(|t| t.1 == on)
        });
        resolved(repo, n, on);
    }

    for (keys, dialog, done, state) in [
        ("shift-m", "Looks fine", "Commented on PR #", "COMMENTED"),
        (
            "shift-d",
            "Please change",
            "Requested changes on PR #",
            "CHANGES_REQUESTED",
        ),
    ] {
        d.key(keys);
        d.settle();
        d.type_text(dialog);
        d.settle();
        d.key("cmd-enter");
        said(&mut d, done);
        is(&format!("{pull}/reviews"), ".[-1].state", state);
        is(&format!("{pull}/reviews"), ".[-1].body", dialog);
    }
    shot(&mut d, "write-changes.png");
    d.key("shift-a");
    d.settle();
    d.key("enter");
    said(&mut d, "Approved PR #");
    is(&format!("{pull}/reviews"), ".[-1].state", "APPROVED");

    for (draft, done) in [(true, "to draft"), (false, "ready for review")] {
        d.key("shift-w");
        d.settle();
        d.key("enter");
        said(&mut d, done);
        is(&pull, ".draft", &draft.to_string());
    }

    for want in ["bug", ""] {
        d.key("l");
        wait(
            &mut d,
            "the labels",
            |a| matches!(&a.modal, Some(sup_coffee::modals::Modal::People(p)) if !p.loading),
        );
        d.type_text("bug");
        d.settle();
        d.key("tab");
        d.key("enter");
        is(&issue, "[.labels[].name]|join(\",\")", want);
        wait(&mut d, "the label in the app", |a| {
            a.open()
                .and_then(|v| v.detail.as_ref())
                .is_some_and(|d| d.labels.nodes.len() == usize::from(!want.is_empty()))
        });
    }

    merge(&mut d, repo, n, "squash", 1);
    let n = open(&mut d, "merge");
    d.key("m");
    d.settle();
    d.key("tab");
    d.settle();
    shot(&mut d, "write-merge.png");
    d.key("escape");
    d.settle();
    merge(&mut d, repo, n, "merge", 2);

    let n = open(&mut d, "close");
    moved_head(&mut d, repo, n);
    d.key("shift-x");
    d.settle();
    d.key("enter");
    said(&mut d, "Closed #");
    is(&format!("repos/{repo}/pulls/{n}"), ".state", "closed");
    is(&format!("repos/{repo}/pulls/{n}"), ".merged", "false");
    println!("ok");
}

/// Someone pushes while the PR is open here: merging must fail, not merge what wasn't seen.
fn moved_head(d: &mut Driver, repo: &str, n: u64) {
    let pull = format!("repos/{repo}/pulls/{n}");
    let (branch, before) = (gh(&pull, ".head.ref"), gh(&pull, ".head.sha"));
    let put = std::process::Command::new("gh")
        .args(["api", "-X", "PUT"])
        .arg(format!("repos/{repo}/contents/late-{n}.txt"))
        .args(["-f", "message=Late push", "-f", "content=bGF0ZQo="])
        .args(["-f", &format!("branch={branch}")])
        .output()
        .unwrap();
    assert!(put.status.success());
    let start = Instant::now();
    while gh(&pull, ".head.sha") == before {
        assert!(start.elapsed() < Duration::from_secs(20), "no late push");
        std::thread::sleep(Duration::from_secs(1));
    }
    d.key("m");
    d.settle();
    d.key("enter");
    wait(d, "the refused merge", |a| {
        let now = a.status.as_deref().unwrap_or_default();
        assert!(!now.starts_with("Merged"), "merged an unseen commit");
        now.starts_with("Error")
    });
    let app = APP.with_borrow(|a| *a).unwrap();
    println!("  it says: {}", app.read(d.cx()).status.as_deref().unwrap());
    is(&pull, ".merged", "false");
    shot(d, "write-refused.png");
}

fn resolved(repo: &str, n: u64, want: bool) {
    let (owner, name) = repo.split_once('/').unwrap();
    let query = format!(
        "query=query{{repository(owner:\"{owner}\",name:\"{name}\"){{pullRequest(number:{n}){{reviewThreads(first:1){{nodes{{isResolved}}}}}}}}}}"
    );
    let out = std::process::Command::new("gh")
        .args(["api", "graphql", "-f", &query, "-q"])
        .arg(".data.repository.pullRequest.reviewThreads.nodes[0].isResolved")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        want.to_string()
    );
    println!("  GitHub agrees: isResolved = {want}");
}

/// Merges the open PR with `method`, which leaves a commit with `parents` parents, and deletes its branch.
fn merge(d: &mut Driver, repo: &str, n: u64, method: &str, parents: usize) {
    let app = APP.with_borrow(|a| *a).unwrap();
    let pull = format!("repos/{repo}/pulls/{n}");
    let branch = gh(&pull, ".head.ref");
    wait(d, "a mergeable PR", |a| {
        a.open()
            .and_then(|v| v.detail.as_ref())
            .is_some_and(|d| d.merge_state_status == "CLEAN")
    });
    d.key("m");
    d.settle();
    let id = method.to_uppercase();
    app.update(d.cx(), |a, _| a.merge_state(|m| m.method = id));
    d.settle();
    d.key("enter");
    said(d, "Merged #");
    is(&pull, ".merged", "true");
    let sha = gh(&pull, ".merge_commit_sha");
    is(
        &format!("repos/{repo}/commits/{sha}"),
        ".parents|length",
        &parents.to_string(),
    );
    let heads = format!("repos/{repo}/git/matching-refs/heads/{branch}");
    is(&heads, "length", "0");
}

fn live(cx: &mut Cx, link: &str) {
    let mut d = cx.driver(cx.windows()[0]);
    wait(&mut d, "first rows of the PR list", |a| {
        !a.filtered.is_empty()
    });
    wait(&mut d, "every PR's details", |a| !a.refreshing);
    shot(&mut d, "live-list.png");
    let link =
        sup_coffee::url_handler::parse_github_link(link).expect("SUP_LIVE is owner/repo#number");
    let app = APP.with_borrow(|a| *a).unwrap();
    app.update(d.cx(), |a, cx| a.open_link(link, cx));
    wait(&mut d, "PR and its diff", |a| {
        a.open().is_some_and(|v| {
            v.detail.is_some()
                && !v.diff.loading
                && (v.diff.err.is_some() || !v.diff.files.is_empty())
        })
    });
    let a = app.read(d.cx());
    let v = a.open().unwrap();
    println!(
        "{} PRs; {} files, {} diff rows",
        a.prs.len(),
        v.diff.files.len(),
        v.diff.rows.len()
    );
    if let Some(e) = &v.diff.err {
        println!("no diff: {e}");
    }
    std::thread::sleep(Duration::from_millis(500));
    shot(&mut d, "live-files.png");
    println!("{}", d.perf(120, coffee::Drive::Scroll("diff")));
    for (key, name) in [
        ("1", "live-conv.png"),
        ("3", "live-commits.png"),
        ("4", "live-checks.png"),
    ] {
        d.key(key);
        shot(&mut d, name);
    }
    if std::env::var_os("SUP_LIVE_CACHE").is_some() {
        // A list of just this PR. The delayed save of the full list must land first.
        std::thread::sleep(Duration::from_millis(700));
        d.settle();
        std::thread::sleep(Duration::from_millis(300));
        let pr = app.read(d.cx()).open().unwrap().pr.clone();
        sup_coffee::cache::save_cached_prs(&[pr]);
    }
    println!("ok");
}
