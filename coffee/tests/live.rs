//! Real GitHub, read-only: `SUP_LIVE=owner/repo#number cargo test -p sup-coffee --test live`.
//! Uses this Mac's `gh` login with a cache of its own. Does nothing without `SUP_LIVE`.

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
    let Ok(pr) = std::env::var("SUP_LIVE") else {
        return println!("skipped: SUP_LIVE is not set");
    };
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
            live(cx, &link);
            // `run_test` ends the process, so nothing else would delete it.
            drop(tmp);
        },
    )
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
