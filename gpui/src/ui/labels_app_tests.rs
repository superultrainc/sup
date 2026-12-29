//! Editing labels in a headless demo app, with keys pressed for real.

use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;

use super::SupApp;
use super::pr_view::PrTab;
use super::threads_app_tests::{Fake, app, isolated, pr7, serve, settle, wait};
use crate::cache::load_cached_labels;

fn labels(app: &Entity<SupApp>, cx: &mut VisualTestContext) -> Vec<String> {
    app.update(cx, |app, _| {
        let d = app.detail.as_ref().unwrap().detail.clone().unwrap();
        d.labels.nodes.iter().map(|l| l.name.clone()).collect()
    })
}

#[gpui::test]
fn labels_are_added_and_removed_from_the_keyboard(cx: &mut TestAppContext) {
    if isolated("labels_app_tests::labels_are_added_and_removed_from_the_keyboard") {
        return;
    }
    let (app, cx) = app(true, cx);
    app.update_in(cx, |app, window, cx| {
        let pr = app.prs.iter().find(|p| p.number == 1426).unwrap().clone();
        app.open_detail(pr, PrTab::Conversation, cx);
        window.focus(&app.focus_handle.clone(), cx);
    });
    cx.run_until_parked();
    let before = labels(&app, cx);
    assert!(!before.contains(&"good first issue".to_string()));

    // Enter alone picks the match; "l" and spaces are typed, not taken as shortcuts.
    cx.simulate_keystrokes("l");
    cx.simulate_input("good first");
    cx.simulate_keystrokes("enter");
    let mut with = before.clone();
    with.push("good first issue".into());
    assert_eq!(labels(&app, cx), with);

    // Labels on the PR are listed first and already checked; tab unchecks one.
    cx.simulate_keystrokes("l");
    cx.simulate_input("good first");
    cx.simulate_keystrokes("tab enter");
    assert_eq!(labels(&app, cx), before);

    // Leaving with escape changes nothing.
    cx.simulate_keystrokes("l tab escape");
    assert_eq!(labels(&app, cx), before);
    app.update(cx, |app, _| assert!(app.picker_modal.is_none()));
}

#[gpui::test]
fn labels_are_fetched_with_the_pr_and_kept(cx: &mut TestAppContext) {
    if isolated("labels_app_tests::labels_are_fetched_with_the_pr_and_kept") {
        return;
    }
    let repo = json!([{"name": "bug", "color": "d73a4a", "description": null},
        {"name": "ui", "color": "0075ca", "description": "Looks"}]);
    let fake = serve(Fake {
        ids: true,
        labels: repo,
        ..Fake::default()
    });
    let (app, cx) = app(false, cx);
    app.update_in(cx, |app, window, cx| {
        app.open_detail(pr7(), PrTab::Conversation, cx);
        window.focus(&app.focus_handle.clone(), cx);
    });
    wait(cx, "the PR and its labels", |cx| {
        load_cached_labels("acme/sup").is_some()
            && app.update(cx, |app, _| {
                app.detail.as_ref().is_some_and(|v| v.detail.is_some())
            })
    });

    // Listed at once, and opening it again asks GitHub nothing.
    for _ in 0..2 {
        cx.simulate_keystrokes("l");
        app.update(cx, |app, _| {
            let pk = app.picker_modal.as_ref().unwrap();
            let names: Vec<_> = pk.cands.iter().map(|c| c.id.as_str()).collect();
            assert_eq!((pk.loading, names), (false, vec!["bug", "ui"]));
        });
        cx.simulate_keystrokes("escape");
    }
    settle(cx);
    assert_eq!(fake.lock().unwrap().label_queries, 1);
}
