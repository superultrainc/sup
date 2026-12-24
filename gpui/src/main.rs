mod agent_links;
mod app_icon;
mod assets;
mod fonts;
mod highlight;
mod images;
mod macos_app;
mod markdown;
mod open_in;
mod power;
mod theme;
mod ui;
mod updater;
mod url_handler;

use sup_core::{cache, demo, diffparse, filter, github, model, openarg, sort};

#[cfg(feature = "screenshot")]
use std::time::Duration;

use gpui::{App, prelude::*};
use gpui_platform::application;

use crate::cache::{load_cached_meta, load_cached_prs};
use crate::openarg::{completions, parse_pr_args, zsh_completion};
use crate::sort::SortColumn;
use crate::ui::pr_view::PrTab;
use crate::ui::{LaunchConfig, SupApp};

fn parse_sort_env(s: &str) -> Option<SortColumn> {
    match s.to_lowercase().as_str() {
        "status" => Some(SortColumn::Status),
        "number" | "#" => Some(SortColumn::Number),
        "repo" => Some(SortColumn::Repo),
        "title" => Some(SortColumn::Title),
        "author" => Some(SortColumn::Author),
        "reviewer" => Some(SortColumn::Reviewer),
        "branch" => Some(SortColumn::Branch),
        "size" | "+/-" => Some(SortColumn::Size),
        _ => None,
    }
}

fn parse_tab_env(s: &str) -> PrTab {
    match s.to_lowercase().as_str() {
        "files" | "diff" => PrTab::Files,
        "commits" => PrTab::Commits,
        "checks" => PrTab::Checks,
        _ => PrTab::Conversation,
    }
}

/// Ensures standard Homebrew / user binary directories are on `PATH` when launched
/// as a macOS `.app` bundle from Finder, Spotlight, or the Dock.
#[cfg(target_os = "macos")]
fn ensure_macos_path() {
    let cur = std::env::var("PATH").unwrap_or_default();
    let home = std::env::var("HOME").unwrap_or_default();
    let extras = [
        if home.is_empty() {
            String::new()
        } else {
            format!("{home}/.local/bin")
        },
        "/opt/homebrew/bin".to_string(),
        "/opt/homebrew/sbin".to_string(),
        "/usr/local/bin".to_string(),
    ];
    let mut parts: Vec<String> = cur
        .split(':')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let mut changed = false;
    for dir in extras {
        if !dir.is_empty() && !parts.iter().any(|p| p == &dir) {
            parts.push(dir);
            changed = true;
        }
    }
    if changed {
        // SAFETY: Called once at process startup in `main` before any worker threads exist.
        unsafe {
            std::env::set_var("PATH", parts.join(":"));
        }
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    ensure_macos_path();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut demo_mode = false;
    let mut mine_mode = false;
    let mut pr_args = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--demo" => demo_mode = true,
            "--mine" | "-m" => mine_mode = true,
            "--version" | "-v" => {
                println!("sup-gpui {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--zsh-completion" => {
                print!("{}", zsh_completion("sup-gpui"));
                return;
            }
            "--complete" => {
                let repo = args.get(i + 1).map(String::as_str).unwrap_or("");
                let meta = load_cached_meta().unwrap_or_default();
                let prs = load_cached_prs().unwrap_or_default();
                for line in completions(repo, &prs, &meta.orgs) {
                    println!("{line}");
                }
                return;
            }
            other => pr_args.push(other.to_string()),
        }
        i += 1;
    }

    let start_pr = if !pr_args.is_empty() {
        let meta = load_cached_meta().unwrap_or_default();
        let prs = if demo_mode {
            demo::demo_prs()
        } else {
            load_cached_prs().unwrap_or_default()
        };
        match parse_pr_args(&pr_args, &prs, &meta.orgs) {
            Ok(pr) => Some(pr),
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::exit(1);
            }
        }
    } else {
        None
    };

    let initial_filter = std::env::var("SUP_INITIAL_FILTER")
        .ok()
        .filter(|s| !s.is_empty());
    let initial_sort = std::env::var("SUP_INITIAL_SORT")
        .ok()
        .and_then(|s| parse_sort_env(&s));
    let initial_open_pr_number = std::env::var("SUP_OPEN_PR")
        .ok()
        .and_then(|s| s.parse::<i64>().ok());
    let initial_tab = std::env::var("SUP_OPEN_TAB")
        .ok()
        .map(|s| parse_tab_env(&s))
        .unwrap_or(PrTab::Conversation);
    let initial_preview = std::env::var("SUP_PREVIEW").ok().as_deref() == Some("1");
    let initial_modal = std::env::var("SUP_OPEN_MODAL")
        .ok()
        .filter(|s| !s.is_empty());
    let screenshot_path = std::env::var("SUP_SCREENSHOT")
        .ok()
        .filter(|s| !s.is_empty());

    let cfg = LaunchConfig {
        demo_mode,
        mine_mode,
        initial_filter,
        initial_sort,
        start_pr,
        initial_open_pr_number,
        initial_tab,
        initial_preview,
        initial_modal,
    };

    let interactive = screenshot_path.is_none();
    let app = application().with_assets(assets::SupAssets);
    if interactive {
        let reopen_cfg = cfg.clone();
        app.on_reopen(move |cx| {
            macos_app::handle_reopen(reopen_cfg.clone(), cx);
        });
        app.on_open_urls(|urls| {
            let mut gh_links = Vec::new();
            for url in urls {
                if let Some(link) = url_handler::parse_github_link(&url) {
                    gh_links.push(link);
                } else {
                    url_handler::open_url_in_browser(&url, false);
                }
            }
            if !gh_links.is_empty() && !macos_app::dispatch_open_github_links(gh_links.clone()) {
                url_handler::push_pending_links(gh_links);
            }
        });
    }
    app.run(move |cx: &mut App| {
        fonts::init_fonts(cx);
        let mut launch_cfg = cfg;
        if interactive {
            app_icon::init_app_icon();
            macos_app::setup_native_app(launch_cfg.clone(), cx);
            macos_app::register_url_dispatcher(cx.to_async(), launch_cfg.clone());
            // Apply any GitHub PR link that launched Sup cold from another app
            if let Some(last) = url_handler::take_pending_links().into_iter().last() {
                match last {
                    url_handler::GithubLink::Pr { pr, tab } => {
                        launch_cfg.start_pr = Some(pr);
                        launch_cfg.initial_tab = tab;
                    }
                    url_handler::GithubLink::PrList { repo_filter } => {
                        launch_cfg.start_pr = None;
                        if let Some(repo) = repo_filter {
                            launch_cfg.initial_filter = Some(format!("#{repo}"));
                        }
                    }
                }
            }
            cx.activate(true);
        }

        let options = macos_app::main_window_options(interactive, cx);
        let task = cx.open_window(options, move |window, cx| {
            cx.new(|cx| SupApp::new(launch_cfg, window, cx))
        });
        cx.spawn(async move |cx| {
            let Ok(handle) = task.await else {
                return;
            };
            if interactive {
                macos_app::set_primary_window(handle);
                let late_links = url_handler::take_pending_links();
                if !late_links.is_empty() {
                    let _ = handle.update(cx, |app, window, cx| {
                        for link in late_links {
                            app.open_github_link(link, cx);
                        }
                        window.activate_window();
                    });
                }
                cx.update(|_| {
                    macos_app::sync_native_window_materials();
                });
            }
            #[cfg(feature = "screenshot")]
            if let Some(out_path) = screenshot_path {
                let wait_ms = std::env::var("SUP_SCREENSHOT_WAIT_MS")
                    .ok()
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(500);
                cx.background_executor()
                    .timer(Duration::from_millis(wait_ms))
                    .await;
                if let Ok(kind) = std::env::var("SUP_DEMO_AUTH_ERROR") {
                    let is_device = kind == "device";
                    let msg = match kind.as_str() {
                        "missing" | "device" => {
                            "gh CLI not installed — install GitHub CLI (`brew install gh`) and run `gh auth login`"
                        }
                        "unauth" => "not signed in to GitHub CLI — run `gh auth login`",
                        other => other,
                    }
                    .to_string();
                    let _ = handle.update(cx, |app, _win, cx| {
                        app.prs.clear();
                        app.filtered.clear();
                        app.loading = false;
                        app.refreshing = false;
                        app.error = Some(msg);
                        if is_device {
                            app.device_auth = Some(ui::DeviceAuthState::Waiting {
                                user_code: "WXYZ-4829".to_string(),
                                verification_uri: "https://github.com/login/device".to_string(),
                            });
                            app.setup_copied_cmd = Some("WXYZ-4829".to_string());
                        }
                        cx.notify();
                    });
                    cx.background_executor()
                        .timer(Duration::from_millis(80))
                        .await;
                }
                if let Some(sy) = std::env::var("SUP_SCREENSHOT_SCROLL_Y")
                    .ok()
                    .and_then(|s| s.parse::<f32>().ok())
                {
                    let _ = handle.update(cx, |app, _win, cx| {
                        if let Some(v) = app.detail.as_mut() {
                            v.scroll_by(sy);
                            cx.notify();
                        }
                    });
                    cx.background_executor()
                        .timer(Duration::from_millis(80))
                        .await;
                }
                let any_handle: gpui::AnyWindowHandle = handle.into();
                let _ = any_handle.update(cx, |_root, window, cx| {
                    window.refresh();
                    let _ = window.draw(cx);
                });
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let res = any_handle.update(cx, |_root, window, cx| {
                    let _ = window.draw(cx);
                    window.render_to_image()
                });
                match res {
                    Ok(Ok(img)) => {
                        if let Err(e) = img.save(&out_path) {
                            eprintln!("Failed to save screenshot to {out_path}: {e}");
                        }
                    }
                    Ok(Err(e)) => eprintln!("render_to_image failed: {e}"),
                    Err(e) => eprintln!("window update failed: {e}"),
                }
                let _ = cx.update(|cx| cx.quit());
            }
            #[cfg(not(feature = "screenshot"))]
            let _ = (&handle, screenshot_path, cx);
        })
        .detach();
    });
}
