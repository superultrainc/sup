//! Image loading in a headless app, with the images served from this machine.

use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;

use crate::images::ImageEntry;
use crate::model::PrDetail;
use crate::ui::pr_view::PrTab;
use crate::ui::{LaunchConfig, SupApp};

const COUNT: usize = 10;

/// Runs the named test again in its own process with throwaway directories and no real token.
/// True in the outer run.
fn isolated(name: &str) -> bool {
    if std::env::var_os("SUP_TEST_CHILD").is_some() {
        return false;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("ui::images_app_tests::{name}"), "--exact"])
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

fn app(cx: &mut TestAppContext) -> (Entity<SupApp>, &mut VisualTestContext) {
    cx.executor().allow_parking();
    let cfg = LaunchConfig {
        demo_mode: true,
        mine_mode: false,
        initial_filter: None,
        initial_sort: None,
        start_pr: None,
        initial_open_pr_number: None,
        initial_tab: PrTab::Conversation,
        initial_preview: false,
        initial_modal: None,
    };
    let (app, cx) = cx.add_window_view(|window, cx| SupApp::new(cfg, window, cx));
    cx.run_until_parked();
    (app, cx)
}

/// Serves an image for links signed "new"; the others have expired.
fn serve() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let root = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut r = BufReader::new(stream);
                let mut first = String::new();
                let _ = r.read_line(&mut first);
                let mut line = String::new();
                while r.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                std::thread::sleep(Duration::from_millis(50));
                let (status, body) = if first.contains("jwt=new") {
                    ("200 OK", crate::demo::demo_image_bytes("stats").unwrap())
                } else {
                    ("403 Forbidden", &b""[..])
                };
                let _ = write!(
                    r.get_mut(),
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = r.get_mut().write_all(body);
            });
        }
    });
    root
}

fn key(i: usize) -> String {
    format!("https://github.com/user-attachments/assets/{i}")
}

/// A PR whose description holds the images, with links signed `jwt`.
fn detail(root: &str, jwt: &str) -> PrDetail {
    let body: String = (0..COUNT).map(|i| format!("![]({})\n", key(i))).collect();
    let html: String = (0..COUNT)
        .map(|i| format!("<img src=\"{root}/private-user-images/{i}.png?jwt={jwt}\">"))
        .collect();
    serde_json::from_value(json!({"body": body, "bodyHTML": html})).unwrap()
}

#[gpui::test]
fn images_queued_with_expired_links_load_with_the_new_ones(cx: &mut TestAppContext) {
    if isolated("images_queued_with_expired_links_load_with_the_new_ones") {
        return;
    }
    let root = serve();
    let (app, cx) = app(cx);
    // The saved PR first, then the fresh one while the first images are on their way.
    app.update(cx, |app, cx| {
        app.queue_images(&detail(&root, "old"), false, cx);
        app.queue_images(&detail(&root, "new"), true, cx);
    });
    let mut state = Vec::new();
    for _ in 0..500 {
        cx.run_until_parked();
        state = app.read_with(cx, |app, _| {
            (0..COUNT)
                .map(|i| match app.image_cache.get(&key(i)) {
                    Some(ImageEntry::Ready(_)) => "ready".to_string(),
                    Some(ImageEntry::Failed(e)) => e.clone(),
                    Some(ImageEntry::Loading) => "loading".to_string(),
                    // Loaded, then dropped to stay in budget: nothing here is on screen.
                    None if app.image_sizes.contains_key(&key(i)) => "ready".to_string(),
                    None => "missing".to_string(),
                })
                .collect()
        });
        if !state.iter().any(|s| s == "loading") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(state.iter().all(|s| s == "ready"), "{state:?}");
}

#[gpui::test]
fn a_diff_image_nobody_queued_is_loaded_when_it_shows(cx: &mut TestAppContext) {
    if isolated("a_diff_image_nobody_queued_is_loaded_when_it_shows") {
        return;
    }
    let (app, cx) = app(cx);
    let url = crate::github::raw_repo_file_url("acme", "sup", "newhead", "a.png");
    app.update(cx, |app, cx| {
        // No free slot, so nothing is downloaded.
        app.images_in_flight = usize::MAX;
        app.request_image(&url, cx);
        assert!(app.image_queue.iter().any(|j| j.download_url == url));
        assert!(matches!(
            app.image_cache.get(&url),
            Some(ImageEntry::Loading)
        ));
    });
}
