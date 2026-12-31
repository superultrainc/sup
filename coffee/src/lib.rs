//! Sup's desktop app drawn with Coffee. GitHub, caches and diffs live in `sup-core`.

// The modules shared with `gpui/` name a few GPUI types; `shim` stands in for them.
extern crate self as gpui;
mod shim;
pub use shim::*;

pub use sup_core::{cache, demo, diffparse, filter, github, model, openarg, sort};

#[path = "../../gpui/src/agent_links.rs"]
pub mod agent_links;
#[path = "../../gpui/src/markdown.rs"]
#[allow(dead_code)]
pub mod markdown;
#[path = "../../gpui/src/open_in.rs"]
pub mod open_in;
#[path = "../../gpui/src/power.rs"]
#[allow(dead_code)]
pub mod power;
#[path = "../../gpui/src/theme.rs"]
#[allow(dead_code)]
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
pub mod images;
pub mod keys;
pub mod list;
pub mod load;
pub mod menus;
pub mod modals;
pub mod piece;
pub mod richtext;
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
