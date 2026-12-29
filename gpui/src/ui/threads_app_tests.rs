//! Review threads in a headless app: keys pressed for real, GitHub faked on this machine.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

use crate::cache::{read_pr_disk_cache, update_pr_disk_cache};
use crate::model::PR;
use crate::ui::pr_view::PrTab;
use crate::ui::threads::thread_key;
use crate::ui::{LaunchConfig, SupApp};

/// Runs the named test again in its own process with throwaway directories and no real token,
/// where changing the environment can't race other tests. True in the outer run.
pub(super) fn isolated(name: &str) -> bool {
    if std::env::var_os("SUP_TEST_CHILD").is_some() {
        return false;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("ui::{name}"), "--exact"])
        .args(["--nocapture", "--test-threads=1"])
        .env("SUP_TEST_CHILD", "1")
        .env("GH_TOKEN", "sup-bench-no-token")
        .env("GITHUB_TOKEN", "sup-bench-no-token")
        .env("GH_CONFIG_DIR", dir.path().join("gh"))
        .env("XDG_CACHE_HOME", dir.path().join("cache"))
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .env("HOME", dir.path())
        .env("SUP_NO_UPDATE_CHECK", "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    true
}

pub(super) fn app(
    demo_mode: bool,
    cx: &mut TestAppContext,
) -> (Entity<SupApp>, &mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(crate::macos_app::bind_edit_keys);
    let cfg = LaunchConfig {
        demo_mode,
        mine_mode: false,
        initial_filter: None,
        initial_sort: None,
        start_pr: None,
        initial_open_pr_number: None,
        initial_tab: PrTab::Files,
        initial_preview: false,
        initial_modal: None,
    };
    let (app, cx) = cx.add_window_view(|window, cx| SupApp::new(cfg, window, cx));
    cx.run_until_parked();
    (app, cx)
}

/// The demo PR with an open thread, its reply field focused and on screen.
fn demo_reply(cx: &mut TestAppContext) -> (Entity<SupApp>, String, &mut VisualTestContext) {
    let (app, cx) = app(true, cx);
    let key = app.update(cx, |app, cx| {
        let pr = app.prs.iter().find(|p| p.number == 1426).unwrap().clone();
        app.open_detail(pr, PrTab::Files, cx);
        app.stage_progress = 2.0;
        let detail = app.detail.as_ref().unwrap().detail.clone().unwrap();
        thread_key(&detail.review_threads.nodes[0])
    });
    cx.run_until_parked();
    app.update_in(cx, |app, window, cx| {
        window.focus(&app.focus_handle.clone(), cx);
        app.focus_reply(&key, cx);
        app.reveal_reply();
    });
    cx.run_until_parked();
    (app, key, cx)
}

fn draft(app: &Entity<SupApp>, key: &str, cx: &mut VisualTestContext) -> (String, String) {
    app.read_with(cx, |app, _| {
        let pr = app.detail.as_ref().unwrap().pr.key();
        let input = &app.thread_ui(&pr, key).unwrap().input;
        let selected = input.selected_text().unwrap_or_default();
        (input.text.clone(), selected.to_string())
    })
}

fn comments(app: &Entity<SupApp>, cx: &mut VisualTestContext) -> usize {
    app.read_with(cx, |app, _| {
        let detail = app.detail.as_ref().unwrap().detail.as_ref().unwrap();
        detail.review_threads.nodes[0].comments.nodes.len()
    })
}

#[gpui::test]
fn editing_keys_work_in_the_reply_field(cx: &mut TestAppContext) {
    if isolated("threads_app_tests::editing_keys_work_in_the_reply_field") {
        return;
    }
    let (app, key, cx) = demo_reply(cx);
    let both = |text: &str, sel: &str| (text.to_string(), sel.to_string());
    cx.simulate_input("one two");
    assert_eq!(draft(&app, &key, cx), both("one two", ""));
    cx.simulate_keystrokes("shift-left shift-left shift-left");
    assert_eq!(draft(&app, &key, cx), both("one two", "two"));
    cx.simulate_keystrokes("cmd-c right cmd-v");
    assert_eq!(draft(&app, &key, cx), both("one twotwo", ""));
    cx.simulate_keystrokes("cmd-a");
    assert_eq!(draft(&app, &key, cx), both("one twotwo", "one twotwo"));
    cx.simulate_keystrokes("cmd-x");
    assert_eq!(draft(&app, &key, cx), both("", ""));
    cx.simulate_keystrokes("cmd-z");
    assert_eq!(draft(&app, &key, cx).0, "one twotwo");
    cx.simulate_keystrokes("cmd-shift-z");
    assert_eq!(draft(&app, &key, cx).0, "");
    cx.simulate_keystrokes("cmd-z enter x shift-up");
    let (text, selected) = draft(&app, &key, cx);
    assert!(
        text.ends_with("\nx") && !selected.is_empty(),
        "{text:?} {selected:?}"
    );
}

#[gpui::test]
fn the_gallery_and_merge_menu_take_the_keyboard(cx: &mut TestAppContext) {
    if isolated("threads_app_tests::the_gallery_and_merge_menu_take_the_keyboard") {
        return;
    }
    let (app, key, cx) = demo_reply(cx);
    cx.simulate_input("hi");
    let before = comments(&app, cx);
    let focused = |app: &Entity<SupApp>, cx: &mut VisualTestContext| {
        app.read_with(cx, |app, _| app.reply_thread().is_some())
    };

    // Opening either one blurs the reply.
    app.update(cx, |app, cx| {
        let v = app.detail.as_mut().unwrap();
        let detail = Arc::make_mut(v.detail.as_mut().unwrap());
        detail.body = "![shot](https://example.invalid/shot.png)".into();
        app.open_gallery(cx);
    });
    cx.run_until_parked();
    assert!(app.read_with(cx, |app, _| app.detail.as_ref().unwrap().gallery.is_some()));
    assert!(!focused(&app, cx));
    // Even a focus left behind takes no keys while the gallery is up.
    app.update(cx, |app, cx| app.focus_reply(&key, cx));
    assert!(!focused(&app, cx));
    cx.simulate_keystrokes("cmd-enter escape");
    assert!(app.read_with(cx, |app, _| app.detail.as_ref().unwrap().gallery.is_none()));
    assert_eq!(
        (comments(&app, cx), draft(&app, &key, cx).0.as_str()),
        (before, "hi")
    );

    app.update(cx, |app, cx| app.focus_reply(&key, cx));
    assert!(focused(&app, cx));
    app.update(cx, |app, cx| app.toggle_merge_menu(cx));
    assert!(!focused(&app, cx));
    app.update(cx, |app, cx| app.focus_reply(&key, cx));
    assert!(!focused(&app, cx));
    cx.simulate_keystrokes("cmd-enter");
    assert_eq!(comments(&app, cx), before);
}

/// What the fake GitHub holds and was asked.
#[derive(Default)]
pub(super) struct Fake {
    /// What the repository's labels are, and how often they were asked for.
    pub labels: Value,
    pub label_queries: usize,
    pub ids: bool,
    pub pending: bool,
    pub resolved: bool,
    pub replies: Vec<Value>,
    pub detail_queries: usize,
}

impl Fake {
    fn detail(&self) -> Value {
        let first = json!({"author": {"login": "max"}, "body": "why?", "createdAt": "2026-12-01T10:00:00Z"});
        let mut nodes = vec![first];
        nodes.extend(self.replies.clone());
        let mut thread = json!({"path": "a.rs", "line": 1, "originalLine": 1,
            "isResolved": self.resolved, "comments": {"nodes": nodes}});
        if self.ids {
            thread["id"] = json!("PRRT_1");
        }
        json!({"title": "t", "reviewThreads": {"nodes": [thread]}})
    }

    fn answer(&mut self, query: &str) -> Value {
        if query.contains("addPullRequestReviewThreadReply") {
            let comment = json!({"author": {"login": "me"}, "body": "because",
                "createdAt": format!("2026-12-02T10:00:0{}Z", self.replies.len())});
            self.replies.push(comment.clone());
            let mut comment = comment;
            comment["state"] = json!(if self.pending { "PENDING" } else { "SUBMITTED" });
            json!({"data": {"addPullRequestReviewThreadReply": {"comment": comment}}})
        } else if query.contains("resolveReviewThread") {
            self.resolved = !query.contains("unresolveReviewThread");
            json!({"data": {}})
        } else if query.contains("reviewThreads(first") {
            self.detail_queries += 1;
            json!({"data": {"repository": {"pullRequest": self.detail()}}})
        } else {
            json!({"data": {}})
        }
    }
}

/// Serves the fake on this machine and points this (child) process at it.
pub(super) fn serve(fake: Fake) -> Arc<Mutex<Fake>> {
    assert!(std::env::var_os("SUP_TEST_CHILD").is_some());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let root = format!("http://{}", listener.local_addr().unwrap());
    // SAFETY: the only test in this process, before the app has started a thread.
    unsafe { std::env::set_var("SUP_TEST_API_ROOT", root) };
    let fake = Arc::new(Mutex::new(fake));
    let served = fake.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut r = BufReader::new(stream);
            let (mut line, mut len) = (String::new(), 0);
            r.read_line(&mut line).unwrap();
            let wants_labels = line.starts_with("GET /repos/acme/sup/labels");
            line.clear();
            while r.read_line(&mut line).is_ok_and(|n| n > 2) {
                if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                    len = n.trim().parse().unwrap();
                }
                line.clear();
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            let query = body["query"].as_str().unwrap_or_default();
            let mut fake = served.lock().unwrap();
            let text = if wants_labels {
                fake.label_queries += 1;
                fake.labels.to_string()
            } else {
                fake.answer(query).to_string()
            };
            drop(fake);
            let _ = write!(
                r.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    fake
}

pub(super) fn pr7() -> PR {
    serde_json::from_value(json!({
        "number": 7, "repository": {"name": "sup", "owner": {"login": "acme"}},
    }))
    .unwrap()
}

/// Lets background work and the fake's replies land until `done`.
pub(super) fn wait(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    for _ in 0..500 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

/// Time for a request that should not happen to show up.
pub(super) fn settle(cx: &mut VisualTestContext) {
    for _ in 0..30 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn cached() -> crate::model::ReviewThread {
    let disk = read_pr_disk_cache(&pr7().key()).unwrap();
    disk.detail.unwrap().review_threads.nodes[0].clone()
}

#[gpui::test]
fn a_reply_and_a_resolve_are_refetched_into_the_cache(cx: &mut TestAppContext) {
    if isolated("threads_app_tests::a_reply_and_a_resolve_are_refetched_into_the_cache") {
        return;
    }
    let fake = serve(Fake {
        ids: true,
        ..Fake::default()
    });
    let (app, cx) = app(false, cx);
    let asked = |fake: &Arc<Mutex<Fake>>| fake.lock().unwrap().detail_queries;
    app.update(cx, |app, cx| app.open_detail(pr7(), PrTab::Files, cx));
    wait(cx, "the detail", |cx| {
        app.read_with(cx, |app, _| app.detail.as_ref().unwrap().detail.is_some())
    });
    let key = app.read_with(cx, |app, _| {
        let detail = app.detail.as_ref().unwrap().detail.as_ref().unwrap();
        thread_key(&detail.review_threads.nodes[0])
    });
    let status = |cx: &mut VisualTestContext| app.read_with(cx, |app, _| app.action_status.clone());
    let reply = |cx: &mut VisualTestContext| {
        app.update(cx, |app, cx| {
            app.focus_reply(&key, cx);
            app.input_mut(crate::ui::text_input::InputId::ThreadReply)
                .unwrap()
                .set_text("because".into());
            app.send_reply(&key, cx);
        });
    };

    assert_eq!(asked(&fake), 1);
    reply(cx);
    wait(cx, "the reply in the cache", |_| {
        cached().comments.nodes.len() == 2
    });
    assert_eq!(asked(&fake), 2);
    assert_eq!(status(cx).as_deref(), Some("Replied on PR #7"));
    assert_eq!(comments(&app, cx), 2);

    fake.lock().unwrap().pending = true;
    reply(cx);
    wait(cx, "the pending reply", |_| {
        cached().comments.nodes.len() == 3
    });
    assert_eq!(
        status(cx).as_deref(),
        Some("Reply on PR #7 is in your pending review, not published yet")
    );

    app.update(cx, |app, cx| app.set_thread_resolved(&key, true, cx));
    wait(cx, "the resolve in the cache", |_| cached().is_resolved);
    app.update(cx, |app, cx| app.set_thread_resolved(&key, false, cx));
    wait(cx, "the unresolve in the cache", |_| !cached().is_resolved);
    settle(cx);
    assert_eq!(asked(&fake), 5);
}

/// Opens a PR whose fresh disk cache predates thread ids, twice, and counts the refetches.
fn open_id_less_cache(cx: &mut TestAppContext, ids: bool) {
    let fake = serve(Fake {
        ids,
        ..Fake::default()
    });
    let old = Fake::default().detail().to_string();
    update_pr_disk_cache(
        &pr7().key(),
        Some(old.as_bytes()),
        Some(Utc::now()),
        None,
        None,
    );
    let (app, cx) = app(false, cx);
    for _ in 0..2 {
        app.update(cx, |app, cx| app.open_detail(pr7(), PrTab::Files, cx));
        wait(cx, "the refetch", |_| {
            fake.lock().unwrap().detail_queries > 0
        });
        settle(cx);
        assert_eq!(fake.lock().unwrap().detail_queries, 1);
        let shown = app.read_with(cx, |app, _| {
            let detail = app.detail.as_ref().unwrap().detail.as_ref().unwrap();
            detail.review_threads.nodes[0].id.clone()
        });
        assert_eq!(shown, if ids { "PRRT_1" } else { "" });
        app.update(cx, |app, cx| app.close_detail(cx));
    }
}

#[gpui::test]
fn a_cache_without_thread_ids_is_refetched_once(cx: &mut TestAppContext) {
    if !isolated("threads_app_tests::a_cache_without_thread_ids_is_refetched_once") {
        open_id_less_cache(cx, true);
    }
}

#[gpui::test]
fn a_reply_that_still_has_no_ids_does_not_loop(cx: &mut TestAppContext) {
    if !isolated("threads_app_tests::a_reply_that_still_has_no_ids_does_not_loop") {
        open_id_less_cache(cx, false);
    }
}
