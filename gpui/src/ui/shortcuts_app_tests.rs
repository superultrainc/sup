//! The shortcuts view in a headless demo app, with keys pressed for real.

use gpui::TestAppContext;

use super::threads_app_tests::{app, isolated};

#[gpui::test]
fn typing_in_the_shortcuts_view_searches_it(cx: &mut TestAppContext) {
    if isolated("shortcuts_app_tests::typing_in_the_shortcuts_view_searches_it") {
        return;
    }
    let (app, cx) = app(true, cx);
    app.update_in(cx, |app, window, cx| {
        window.focus(&app.focus_handle.clone(), cx)
    });
    cx.simulate_keystrokes("?");
    cx.simulate_input("theme");
    app.update(cx, |app, _| {
        assert!(app.help_mode && app.theme_modal.is_none());
        assert_eq!(app.help_input.as_str(), "theme");
    });
    cx.simulate_keystrokes("escape escape t");
    app.update(cx, |app, _| {
        assert!(!app.help_mode && app.theme_modal.is_some())
    });
}

#[gpui::test]
fn approve_and_comment_open_with_the_listed_keys(cx: &mut TestAppContext) {
    if isolated("shortcuts_app_tests::approve_and_comment_open_with_the_listed_keys") {
        return;
    }
    let (app, cx) = app(true, cx);
    app.update_in(cx, |app, window, cx| {
        window.focus(&app.focus_handle.clone(), cx)
    });
    cx.simulate_input("A");
    app.update(cx, |app, _| {
        assert!(app.confirm_modal.is_some());
        app.confirm_modal = None;
    });
    cx.simulate_input("M");
    app.update(cx, |app, _| assert!(app.comment_modal.is_some()));
}
