//! Sup's desktop app drawn with Coffee. GitHub, caches and diffs live in `sup-core`.

// The modules shared with `gpui/` name a few GPUI types; `shim` stands in for them.
extern crate self as gpui;
mod shim;
pub use shim::*;

pub use sup_core::{cache, demo, diffparse, filter, github, model, openarg, sort};

#[path = "../../gpui/src/agent_links.rs"]
pub mod agent_links;
#[path = "../../gpui/src/highlight.rs"]
pub mod highlight;
#[path = "../../gpui/src/open_in.rs"]
pub mod open_in;
#[path = "../../gpui/src/power.rs"]
#[allow(dead_code)]
pub mod power;
#[path = "../../gpui/src/theme.rs"]
#[allow(dead_code, clippy::if_same_then_else)]
pub mod theme;
#[path = "../../gpui/src/url_handler.rs"]
#[allow(dead_code)]
pub mod url_handler;

pub mod actions;
pub mod app;
pub mod conversation;
pub mod detail;
pub mod diff;
pub mod fonts;
pub mod html;
pub mod images;
pub mod keys;
pub mod list;
pub mod load;
pub mod menus;
pub mod modals;
pub mod piece;
pub mod player;
pub mod richtext;
pub mod tree;
pub mod webkit;
pub mod widgets;

/// Where the shared modules look for these.
pub mod ui {
    pub mod pr_view {
        pub use crate::app::PrTab;
    }
}
pub mod macos_app {
    pub fn has_native_pane_glass() -> bool {
        false
    }
}

/// Opens the main window and starts loading. The app and the tests both begin here.
pub fn open(cfg: app::Launch, w: f32, h: f32, cx: &mut coffee::Cx) -> coffee::Entity<app::SupApp> {
    let app = cx.new(app::SupApp::new(&cfg));
    menus::install(&app, cx);
    widgets::match_appearance();
    open_window(app, coffee::Window::new("Sup").size(w, h), cx);
    app.update(cx, |this, cx| {
        this.tree = Some(cx.new(tree::Tree::new(app)));
        this.start(cfg, cx)
    });
    app
}

/// See-through only for a glass material: Coffee redraws just what changed, but only in an opaque window.
fn open_window(app: coffee::Entity<app::SupApp>, window: coffee::Window, cx: &mut coffee::Cx) {
    let window = window
        .min_size(760.0, 480.0)
        .transparent_titlebar()
        .traffic_lights(16.0, 18.0);
    let window = match theme::current_material().is_glass() {
        true => window.vibrancy(coffee::Material::UnderWindow),
        false => window,
    };
    cx.window(window, app);
}

/// Swaps the window for one of the other kind, in the same place. A window can't change kind once open.
pub fn reopen_window(app: coffee::Entity<app::SupApp>, cx: &mut coffee::Cx) {
    let old = cx.this_window();
    let at = cx.window_frame(old);
    let scrolled = ["conv", "diff", "rows", "tree", "list"].map(|k| (k, cx.scroll_offset(k)));
    open_window(
        app,
        coffee::Window::new("Sup")
            .size(at.w, at.h)
            .position(at.x, at.y),
        cx,
    );
    cx.close_window(old);
    coffee::on_main(move |cx| {
        for (key, to) in scrolled {
            cx.scroll_to(key, to, false);
        }
    });
}

/// Whether every window is covered, minimised or hidden.
pub(crate) fn hidden_app() -> bool {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return false;
    };
    let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    !app.occlusionState()
        .contains(objc2_app_kit::NSApplicationOcclusionState::Visible)
}

pub(crate) fn reduce_motion() -> bool {
    let w = objc2_app_kit::NSWorkspace::sharedWorkspace();
    // SAFETY: a documented property that takes nothing and returns a BOOL.
    unsafe { objc2::msg_send![&w, accessibilityDisplayShouldReduceMotion] }
}
