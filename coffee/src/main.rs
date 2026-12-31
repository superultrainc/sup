use sup_coffee::app::{Launch, PrTab, SupApp};
use sup_coffee::cache::{load_cached_meta, load_cached_prs};
use sup_coffee::openarg::{completions, parse_pr_args, zsh_completion};
use sup_coffee::sort::SortColumn;
use sup_coffee::{demo, url_handler};

fn sort_named(s: &str) -> Option<SortColumn> {
    let s = s.to_lowercase();
    let s = if s == "+/-" {
        "size"
    } else if s == "#" {
        "number"
    } else {
        &s
    };
    SortColumn::ALL.into_iter().find(|c| c.name() == s)
}

/// Apps opened from Finder get a bare PATH; `gh` and `git` live in these.
fn fix_path() {
    let mut path = std::env::var("PATH").unwrap_or_default();
    let home = std::env::var("HOME").unwrap_or_default();
    for dir in [
        format!("{home}/.local/bin"),
        "/opt/homebrew/bin".into(),
        "/opt/homebrew/sbin".into(),
        "/usr/local/bin".into(),
    ] {
        if !path.split(':').any(|p| p == dir) {
            path = format!("{path}:{dir}");
        }
    }
    // SAFETY: nothing else is running yet.
    unsafe { std::env::set_var("PATH", path) };
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.is_empty())
}

fn main() {
    fix_path();
    let mut cfg = Launch::default();
    let mut pr_args = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--demo" => cfg.demo = true,
            "--mine" | "-m" => cfg.mine = true,
            "--version" | "-v" => return println!("sup-coffee {}", env!("CARGO_PKG_VERSION")),
            "--zsh-completion" => return print!("{}", zsh_completion("sup-coffee")),
            "--complete" => {
                let meta = load_cached_meta().unwrap_or_default();
                let prs = load_cached_prs().unwrap_or_default();
                let lines = completions(&args.next().unwrap_or_default(), &prs, &meta.orgs);
                return lines.iter().for_each(|l| println!("{l}"));
            }
            _ => pr_args.push(a),
        }
    }
    if !pr_args.is_empty() {
        let meta = load_cached_meta().unwrap_or_default();
        let prs = if cfg.demo {
            demo::demo_prs()
        } else {
            load_cached_prs().unwrap_or_default()
        };
        match parse_pr_args(&pr_args, &prs, &meta.orgs) {
            Ok(pr) => cfg.pr = Some(pr),
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::exit(1);
            }
        }
    }
    cfg.filter = env("SUP_INITIAL_FILTER");
    cfg.sort = env("SUP_INITIAL_SORT").and_then(|s| sort_named(&s));
    cfg.pr_number = env("SUP_OPEN_PR").and_then(|s| s.parse().ok());
    cfg.tab = env("SUP_OPEN_TAB").map(|s| PrTab::from_name(&s));
    cfg.preview = env("SUP_PREVIEW").as_deref() == Some("1");
    cfg.modal = env("SUP_OPEN_MODAL");
    let size = |name: &str, or: f32| env(name).and_then(|s| s.parse().ok()).unwrap_or(or);
    let (w, h) = (size("SUP_WINDOW_W", 1360.0), size("SUP_WINDOW_H", 860.0));

    coffee::run(move |cx| {
        let app = sup_coffee::open(cfg, w, h, cx);
        cx.on_open_urls(&app, |this: &mut SupApp, urls, cx| {
            for url in urls {
                match url_handler::parse_github_link(url) {
                    Some(link) => this.open_link(link, cx),
                    None => url_handler::open_url_in_browser(url, false),
                }
            }
            if let Some(w) = cx.windows().first() {
                cx.activate_window(*w);
            }
        });
    });
}
