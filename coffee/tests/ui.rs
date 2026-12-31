//! The app in a hidden window: keys and clicks in, tree and pictures out. `SUP_SHOTS=dir` saves the pictures.

use std::time::Duration;

use coffee::{Cx, Driver, Entity};
use sup_coffee::app::{Launch, PrTab, SupApp};

thread_local! {
    static APP: std::cell::RefCell<Option<Entity<SupApp>>> = const { std::cell::RefCell::new(None) };
}

fn app<R>(d: &mut Driver, f: impl FnOnce(&SupApp) -> R) -> R {
    let app = APP.with_borrow(|a| *a).unwrap();
    f(app.read(d.cx()))
}

fn said(d: &mut Driver, s: &str) {
    wait(d, s, |d| {
        app(d, |a| a.status.as_deref().is_some_and(|t| t.contains(s)))
    });
}

fn wait(d: &mut Driver, what: &str, ok: impl Fn(&mut Driver) -> bool) {
    for _ in 0..250 {
        d.settle();
        if ok(d) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("never happened: {what}\n{}", d.tree(None));
}

fn has(d: &mut Driver, s: &str) -> bool {
    d.tree(None).contains(s)
}

fn shot(d: &mut Driver, name: &str) {
    if let Some(dir) = std::env::var_os("SUP_SHOTS") {
        d.settle();
        let path = std::path::Path::new(&dir).join(format!("{name}.png"));
        println!("{}", d.shot(path.to_str().unwrap()));
    }
}

fn main() {
    let tmp = tempfile::tempdir().unwrap();
    // SAFETY: nothing else is running yet. No test may reach a real token, cache or setting.
    unsafe {
        for name in ["cache", "config", "gh"] {
            std::fs::create_dir_all(tmp.path().join(name)).unwrap();
        }
        std::env::set_var("XDG_CACHE_HOME", tmp.path().join("cache"));
        std::env::set_var("XDG_CONFIG_HOME", tmp.path().join("config"));
        std::env::set_var("GH_CONFIG_DIR", tmp.path().join("gh"));
        std::env::set_var("GH_TOKEN", "sup-test-no-token");
        for (k, v) in [("SUP_THEME", "cinder-peak"), ("SUP_MATERIAL", "opaque")] {
            if std::env::var_os(k).is_none() {
                std::env::set_var(k, v);
            }
        }
    }
    sup_coffee::widgets::STILL.store(true, std::sync::atomic::Ordering::Relaxed);
    coffee::run_test(
        |cx| {
            let app = sup_coffee::open(
                Launch {
                    demo: true,
                    ..Default::default()
                },
                1360.0,
                860.0,
                cx,
            );
            APP.set(Some(app));
        },
        move |cx| {
            pages(cx);
            bodies(cx);
            list(cx);
            threads(cx);
            diff(cx);
            material(cx);
            reviews(cx);
            links(cx);
            println!("ok");
            // `run_test` ends the process, so nothing else would delete it.
            drop(tmp);
        },
    )
}

fn pages(cx: &mut Cx) {
    let mut d = cx.driver(cx.windows()[0]);
    d.settle();
    shot(&mut d, "list");
    d.key("j");
    d.key("space");
    wait(&mut d, "preview", |d| d.anchor("preview").is_some());
    shot(&mut d, "preview");
    d.key("space");
    d.key("k");
    d.key("enter");
    wait(&mut d, "conversation", |d| d.anchor("conv").is_some());
    shot(&mut d, "conv");
    d.key("2");
    wait(&mut d, "files", |d| d.anchor("diff").is_some());
    std::thread::sleep(Duration::from_millis(300));
    shot(&mut d, "files");
    d.key("3");
    shot(&mut d, "commits");
    d.key("4");
    shot(&mut d, "checks");
    d.key("m");
    wait(&mut d, "merge dialog", |d| has(d, "Merge PR #"));
    shot(&mut d, "merge");
    d.key("escape");
    for (key, name, says) in [
        ("cmd-k", "palette", " commands"),
        ("shift-a", "confirm", "Approve PR #"),
        ("shift-m", "comment", "Comment on PR #"),
        ("r", "reviewers", "Request reviewers"),
        ("l", "labels", "Labels"),
        ("t", "themes", "Cobalt Foundry"),
        ("?", "help", "Keyboard Shortcuts"),
    ] {
        d.key(key);
        wait(&mut d, name, |d| {
            d.anchor("modal").is_some() && has(d, says)
        });
        shot(&mut d, name);
        d.key("escape");
        d.settle();
        assert!(d.anchor("modal").is_none(), "{name} closed on escape");
    }
    d.key("escape");
    d.settle();
    assert!(
        !app(&mut d, |a| a.detail_open),
        "escape goes back to the list"
    );
}

/// GitHub's HTML, not the markdown: what a bot hides in a body stays hidden.
fn bodies(cx: &mut Cx) {
    let mut d = cx.driver(cx.windows()[0]);
    d.key("enter");
    wait(&mut d, "conversation", |d| d.anchor("conv").is_some());
    let me = APP.with_borrow(|a| *a).unwrap();
    let wide = "wide ".repeat(60);
    let html = format!(
        r#"<table><tbody><tr><td><img src="demo:stats" width="16" height="16"> <a href="https://x.y">web</a></td>
        <td><relative-time datetime="2020-02-03T12:00:00Z">then</relative-time></td></tr></tbody></table>
        <details><summary>More</summary><p>inside it</p></details><pre>{wide}</pre>"#
    );
    me.update(d.cx(), |a, cx| {
        let v = a.detail.as_mut().unwrap();
        let mut now = (**v.detail.as_ref().unwrap()).clone();
        now.body = "[vc]: #secret\n<relative-time>".into();
        now.body_html = html;
        let now = std::sync::Arc::new(now);
        v.detail = Some(now.clone());
        a.queue_images(&now, true, cx);
    });
    wait(&mut d, "the table", |d| has(d, "on Feb 3, 2020"));
    assert!(!has(&mut d, "secret") && !has(&mut d, "relative-time"));
    let icon = app(&mut d, |a| {
        let prims = a.conv.pieces.iter().flat_map(|p| &p.prims);
        let sizes = prims.filter_map(|p| match p {
            sup_coffee::piece::Prim::Image { w, h, .. } => Some((*w, *h)),
            _ => None,
        });
        sizes.collect::<Vec<_>>()
    });
    assert!(icon[0].0 == 16.0 && icon[0].1 <= 16.0, "{icon:?}");
    assert!(!has(&mut d, "inside it"), "details start closed");
    let fold = |d: &mut Driver| {
        let top = d.anchor("conv").unwrap().y;
        let y = app(d, |a| {
            let folds = |p: &sup_coffee::piece::Piece| {
                p.prims.iter().any(|p| {
                    matches!(
                        p,
                        sup_coffee::piece::Prim::Button {
                            act: sup_coffee::app::Act::Flip(_),
                            ..
                        }
                    )
                })
            };
            let at = a.conv.pieces.iter().position(folds).unwrap();
            let above: f32 = a.conv.pieces[..at].iter().map(|p| p.h).sum();
            above + 10.0
        });
        d.click(100.0, top + y);
    };
    fold(&mut d);
    wait(&mut d, "the details open", |d| has(d, "inside it"));
    fold(&mut d);
    wait(&mut d, "the details closed", |d| !has(d, "inside it"));
    let key = app(&mut d, |a| {
        let prims = a.conv.pieces.iter().flat_map(|p| &p.prims);
        let mut keys = prims.filter_map(|p| match p {
            sup_coffee::piece::Prim::Scroll { key, .. } => Some(key.clone()),
            _ => None,
        });
        keys.next().expect("the wide line scrolls")
    });
    let r = d.anchor(&key).expect("it is on screen");
    let at = coffee::pt(r.x + 100.0, r.y + 5.0);
    d.scroll(at, coffee::pt(-80.0, 0.0), false);
    d.settle();
    assert!(
        d.cx().scroll_offset(&key).x > 0.0,
        "sideways moves the code"
    );
    assert_eq!(d.cx().scroll_offset("conv").y, 0.0);
    d.scroll(at, coffee::pt(0.0, -80.0), false);
    d.settle();
    assert!(d.cx().scroll_offset("conv").y > 0.0, "down moves the page");
    d.key("escape");
    d.settle();
}

fn list(cx: &mut Cx) {
    let mut d = cx.driver(cx.windows()[0]);
    d.key("space");
    wait(&mut d, "preview", |d| d.anchor("preview").is_some());
    let width = |d: &mut Driver| app(d, |a| sup_coffee::list::preview_width(a, 1360.0));
    let was = width(&mut d);
    let edge = 1360.0 - was;
    d.drag(coffee::pt(edge, 400.0), coffee::pt(edge - 100.0, 400.0), 5);
    d.settle();
    assert!(
        (width(&mut d) - was - 100.0).abs() < 6.0,
        "dragging widens the preview: {was} -> {}",
        width(&mut d)
    );
    d.double_click(edge - 100.0, 400.0);
    d.settle();
    assert_eq!(width(&mut d), was, "double-click resets it");
    d.key("space");
    let all = app(&mut d, |a| a.filtered.len());
    assert!(all > 50, "the demo list is there");
    d.key("j");
    d.key("j");
    assert_eq!(app(&mut d, |a| a.cursor), 2);
    d.key("shift-g");
    assert_eq!(app(&mut d, |a| a.cursor), all - 1);
    d.key("g");

    d.key("/");
    d.settle();
    assert!(d.is_focused("search"));
    d.type_text("text");
    d.settle();
    let (some, text) = app(&mut d, |a| (a.filtered.len(), a.filter.filter_text.clone()));
    assert_eq!(
        text, "text",
        "typing goes to the search field, not to shortcuts"
    );
    assert!(some > 0 && some < all, "{some} of {all} match");
    d.key("escape");
    d.key("escape");
    d.settle();
    assert!(!d.is_focused("search"));
    assert_eq!(app(&mut d, |a| a.filtered.len()), all);

    d.key("s");
    d.settle();
    assert!(app(&mut d, |a| a.filtered.len()) < all, "status filter");
    d.key("escape");
    d.key("p");
    d.settle();
    let one_repo = app(&mut d, |a| {
        a.filtered
            .iter()
            .all(|p| p.repository.name == a.filtered[0].repository.name)
    });
    assert!(one_repo, "repo filter");
    d.key("escape");
    d.settle();
    assert_eq!(
        app(&mut d, |a| a.filtered.len()),
        all,
        "escape clears the filters"
    );
}

fn first_thread(d: &mut Driver) -> Option<(bool, usize)> {
    app(d, |a| {
        let t = a.open()?.detail.as_ref()?.review_threads.nodes.first()?;
        Some((t.is_resolved, t.comments.nodes.len()))
    })
}

fn threads(cx: &mut Cx) {
    let mut d = cx.driver(cx.windows()[0]);
    // The first PR with an open thread.
    let key = loop {
        d.key("d");
        wait(&mut d, "detail", |d| {
            app(d, |a| a.open().is_some_and(|v| v.detail.is_some()))
        });
        let key = app(&mut d, |a| {
            let t = a.open()?.detail.as_ref()?.review_threads.nodes.first()?;
            (!t.is_resolved).then(|| sup_coffee::diff::thread_key(t))
        });
        if let Some(k) = key {
            break k;
        }
        d.key("escape");
        d.key("j");
    };
    let field = format!("reply:{key}");
    d.key("n");
    wait(&mut d, "the reply field", |d| d.anchor(&field).is_some());
    let (_, before) = first_thread(&mut d).unwrap();
    println!("{}", d.type_into(&field, "Looks right to me"));
    d.settle();
    shot(&mut d, "reply");
    d.key("cmd-enter");
    said(&mut d, "Replied on PR #");
    assert_eq!(first_thread(&mut d).unwrap(), (false, before + 1));
    wait(&mut d, "the reply on screen", |d| {
        has(d, "Looks right to me")
    });
    d.key("escape");
    let go = |d: &mut Driver, on| {
        let app = APP.with_borrow(|a| *a).unwrap();
        app.update(d.cx(), |a, cx| {
            a.run(sup_coffee::app::Act::Resolve(key.clone(), on), cx)
        });
        wait(d, "resolving", |d| first_thread(d).unwrap().0 == on);
    };
    go(&mut d, true);
    assert!(d.anchor(&field).is_none(), "a resolved thread folds");
    shot(&mut d, "resolved");
    go(&mut d, false);
}

fn diff(cx: &mut Cx) {
    let mut d = cx.driver(cx.windows()[0]);
    d.key("g");
    let was = app(&mut d, |a| a.open().unwrap().diff.split);
    d.key("s");
    d.settle();
    assert_ne!(app(&mut d, |a| a.open().unwrap().diff.split), was);
    shot(&mut d, "split");
    d.key("s");
    d.settle();
    shot(&mut d, "unified");
    let rows = |d: &mut Driver| app(d, |a| a.open().unwrap().diff.tops.len());
    let full = rows(&mut d);
    d.key("x");
    d.settle();
    assert!(rows(&mut d) < full, "x folds the file");
    d.key("x");
    d.settle();
    assert_eq!(rows(&mut d), full);

    let tree = |d: &mut Driver| app(d, |a| a.tree.unwrap()).read(d.cx()).on;
    assert_eq!(tree(&mut d), 0);
    d.scroll(coffee::pt(800.0, 500.0), coffee::pt(0.0, -3000.0), false);
    wait(&mut d, "the tree follows a scroll down", |d| {
        let (y, on) = (d.cx().scroll_offset("diff").y, tree(d));
        // It hears of a scroll by the row, so it may be one behind.
        app(d, |a| {
            let v = &a.open().unwrap().diff;
            on > 0 && (v.file_at(y - 21.0)..=v.file_at(y + 21.0)).contains(&on)
        })
    });
    d.scroll(coffee::pt(800.0, 500.0), coffee::pt(0.0, 3000.0), false);
    wait(&mut d, "and back up", |d| tree(d) == 0);

    d.key("/");
    d.settle();
    assert!(d.is_focused("find"));
    d.type_text("e");
    d.settle();
    let at = |d: &mut Driver| {
        app(d, |a| {
            a.open()
                .unwrap()
                .search
                .as_ref()
                .map(|s| (s.at, s.hits.len()))
        })
    };
    let (first, n) = at(&mut d).unwrap();
    assert!(n > 1 && first == 0, "find has {n} hits");
    d.key("enter");
    assert_eq!(at(&mut d).unwrap().0, 1);
    shot(&mut d, "find");
    // Folding takes rows away, so the hits have to be found again.
    let last = |d: &mut Driver| {
        app(d, |a| {
            let v = a.open().unwrap();
            let end = v.search.as_ref().unwrap().hits.last().copied();
            (end, v.diff.rows.len())
        })
    };
    let fold = |d: &mut Driver, by: isize| {
        let app = APP.with_borrow(|a| *a).unwrap();
        app.update(d.cx(), |a, cx| {
            for i in 0..a.open().unwrap().diff.files.len() {
                a.run(sup_coffee::app::Act::ToggleFile(i), cx);
            }
            a.find_step(by, cx);
        });
        d.settle();
    };
    fold(&mut d, -1);
    d.key("enter");
    d.settle();
    let (end, rows) = last(&mut d);
    assert!(end.is_none_or(|i| i < rows), "a stale hit");
    assert!(at(&mut d).unwrap().1 < n);
    fold(&mut d, 1);
    assert_eq!(at(&mut d).unwrap().1, n, "unfolding finds them all again");
    d.key("escape");
    d.settle();
    assert!(at(&mut d).is_none());
    d.key("escape");
    d.settle();
}

/// Glass needs a see-through window and the rest an opaque one, so the window is swapped.
fn material(cx: &mut Cx) {
    let first = cx.windows()[0];
    let at = cx.window_frame(first);
    let mut d = cx.driver(first);
    d.key("d");
    d.settle();
    d.scroll(coffee::pt(800.0, 500.0), coffee::pt(0.0, -600.0), false);
    let y = d.cx().scroll_offset("diff").y;
    assert!(y > 0.0);
    drop(d);
    let app = APP.with_borrow(|a| *a).unwrap();
    for id in ["frosted-glass", "opaque"] {
        let was = cx.windows()[0];
        let mut d = cx.driver(was);
        app.update(d.cx(), |a, cx| {
            a.run(sup_coffee::app::Act::SetMaterial(id), cx);
        });
        drop(d);
        std::thread::sleep(Duration::from_millis(50));
        let now = cx.windows();
        assert!(now.last() != Some(&was), "{id}: {now:?}");
        let new = *now.last().unwrap();
        assert_eq!(cx.window_frame(new), at, "{id} moved the window");
        let mut d = cx.driver(new);
        d.settle();
        assert_eq!(d.cx().windows(), [new], "{id} left the old window");
        assert_eq!(d.cx().scroll_offset("diff").y, y, "{id} lost the place");
        shot(&mut d, id);
    }
    let last = cx.windows()[0];
    let mut d = cx.driver(last);
    d.key("escape");
    d.settle();
}

fn reviews(cx: &mut Cx) {
    let mut d = cx.driver(cx.windows()[0]);
    d.key("shift-m");
    wait(&mut d, "comment dialog", |d| d.anchor("modal").is_some());
    d.type_text("Nice work");
    d.settle();
    d.key("cmd-enter");
    said(&mut d, "Commented on PR #");
    let n = app(&mut d, |a| a.current_pr().unwrap().number);
    d.key("shift-a");
    wait(&mut d, "approve dialog", |d| d.anchor("modal").is_some());
    d.key("enter");
    said(&mut d, "Approved PR #");
    let approved = app(&mut d, |a| {
        let p = a.prs.iter().find(|p| p.number == n);
        p.is_some_and(|p| p.review_decision.as_deref() == Some("APPROVED"))
    });
    assert!(approved, "the list shows the approval");
}

fn links(cx: &mut Cx) {
    let mut d = cx.driver(cx.windows()[0]);
    let pr = app(&mut d, |a| a.prs[5].clone());
    let url = format!("{}/files", pr.url().replace("https://", "sup://"));
    let link = sup_coffee::url_handler::parse_github_link(&url).expect("a sup:// link");
    let e = APP.with_borrow(|a| *a).unwrap();
    e.update(d.cx(), |a, cx| a.open_link(link, cx));
    d.settle();
    let at = app(&mut d, |a| a.open().map(|v| (v.pr.number, v.tab)));
    assert_eq!(at, Some((pr.number, PrTab::Files)), "{url}");
}
