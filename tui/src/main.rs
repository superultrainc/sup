//! `sup`: your GitHub pull requests in the terminal.

mod ansi;
mod app;
mod checks;
mod comment;
mod conversation;
mod demo;
mod detail;
mod diffview;
mod editor;
mod fatal;
mod feedback;
mod gallery;
mod images;
mod imgtable;
mod input;
mod kitty;
mod list;
mod markdown;
mod merge;
mod palette;
mod picker;
mod signin;
mod style;
mod sys;
mod term;
mod theme;
mod ui;
mod update;
mod updating;

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::io::{IsTerminal as _, Write as _};
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use sup_core::github::{self, MetaCache};
use sup_core::{cache, openarg};

use app::{App, Cmd, Config, Msg, env};

const USAGE: &str = "\
Usage: sup [options] [PR]

  PR                 #123, a PR URL, owner/repo#123, or repo 123
  -m, --mine         only PRs that involve you
  --demo             sample data, no GitHub access
  --zsh-completion   print the zsh completion script
  -v, --version      print the version
  -h, --help         show this help

Commands:
  sup update         install the latest release
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            say(&e.to_string());
            ExitCode::FAILURE
        }
    }
}

fn error(e: anyhow::Error) -> String {
    format!("Error: {e:#}")
}

fn run(args: &[String]) -> Result<(), String> {
    if let [only] = args {
        match only.as_str() {
            "update" => return update::run_update().map_err(error),
            "--version" | "-v" => {
                println!("sup {}", update::current_version());
                return Ok(());
            }
            "--help" | "-h" => {
                print!("{USAGE}");
                return Ok(());
            }
            _ => {}
        }
    }
    let (mut demo, mut mine) = (false, false);
    let mut pr_args = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        match arg.as_str() {
            "--demo" => demo = true,
            "--mine" | "-m" => mine = true,
            "--complete" => {
                let repo = args.get(i + 1).map_or("", String::as_str);
                let prs = cache::load_cached_prs().unwrap_or_default();
                for line in openarg::completions(repo, &prs, &cached_orgs()) {
                    println!("{line}");
                }
                return Ok(());
            }
            "--zsh-completion" => {
                print!("{}", openarg::zsh_completion("sup"));
                return Ok(());
            }
            flag if flag.starts_with('-') => {
                return Err(format!("Error: unknown option {flag}\n\n{USAGE}"));
            }
            _ => pr_args.push(arg.clone()),
        }
    }
    let open = if pr_args.is_empty() {
        None
    } else if demo {
        let prs: Vec<_> = demo::stubs().iter().map(github::PrStub::as_pr).collect();
        let orgs = [demo::ORG.to_string()];
        Some(openarg::parse_pr_args(&pr_args, &prs, &orgs).map_err(error)?)
    } else {
        let prs = cache::load_cached_prs().unwrap_or_default();
        Some(openarg::parse_pr_args(&pr_args, &prs, &cached_orgs()).map_err(error)?)
    };

    let mut signed_out = false;
    let (orgs, current_user) = if demo {
        (vec![demo::ORG.to_string()], demo::USER.to_string())
    } else {
        match github::load_gh_token()
            .map_err(error)
            .and_then(|_| who_and_where(mine))
        {
            Ok(who) => who,
            // Sign in from the UI, unless there's nobody there to do it.
            Err(e) if signin::needs_sign_in(&e) && std::io::stdout().is_terminal() => {
                signed_out = true;
                (orgs_from_env(), String::new())
            }
            Err(e) => return Err(e),
        }
    };
    let app = run_ui(Config {
        demo,
        mine,
        orgs,
        current_user,
        open,
        signed_out,
    })
    .map_err(|e| format!("Error: {e}"))?;
    if app.prs_dirty {
        cache::save_cached_prs(&app.prs);
    }
    if let Some(exe) = &app.restart {
        return Err(format!("Error: couldn't restart: {}", sys::restart(exe)));
    }
    if demo {
        return Ok(());
    }
    match &app.checkout {
        Some(pr) => sys::checkout(pr),
        None => {
            // No stale folder for the shell wrapper to cd into.
            let _ = std::fs::remove_file(sys::selection_path());
            Ok(())
        }
    }
}

fn cached_orgs() -> Vec<String> {
    cache::load_cached_meta()
        .map(|m| m.orgs)
        .unwrap_or_default()
}

fn orgs_from_env() -> Vec<String> {
    env("SUP_ORG")
        .split(',')
        .map(|o| o.trim().to_string())
        .filter(|o| !o.is_empty())
        .collect()
}

/// The orgs to list and the user's login, from the cache when it has them; the
/// UI refreshes both in the background.
fn who_and_where(mine: bool) -> Result<(Vec<String>, String), String> {
    let meta = cache::load_cached_meta().unwrap_or(MetaCache {
        orgs: Vec::new(),
        current_user: String::new(),
    });
    let from_env = orgs_from_env();
    let fixed = mine || !from_env.is_empty();
    if fixed && !meta.current_user.is_empty() {
        return Ok((from_env, meta.current_user));
    }
    if !fixed && !meta.orgs.is_empty() {
        return Ok((meta.orgs, meta.current_user));
    }
    let (user, orgs) = github::fetch_viewer().map_err(error)?;
    cache::save_cached_meta(&MetaCache {
        orgs: orgs.clone(),
        current_user: user.clone(),
    });
    let orgs = if fixed { from_env } else { orgs };
    // With no orgs, the search still covers your own repos and PRs.
    Ok((orgs, user))
}

/// A message due later. Ordered by time, then by when it was queued.
struct Timer(Instant, u64, Msg);

impl PartialEq for Timer {
    fn eq(&self, o: &Timer) -> bool {
        (self.0, self.1) == (o.0, o.1)
    }
}
impl Eq for Timer {}
impl PartialOrd for Timer {
    fn partial_cmp(&self, o: &Timer) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Timer {
    fn cmp(&self, o: &Timer) -> std::cmp::Ordering {
        (self.0, self.1).cmp(&(o.0, o.1))
    }
}

/// `eprintln!` panics if the terminal is gone, which would lose requests in flight.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

/// Waits for reviews, merges and the like sent just before quitting, and says
/// so if one failed. Ctrl+C skips the wait.
fn finish_writes(app: &mut App, tx: &mpsc::Sender<Msg>, rx: &mpsc::Receiver<Msg>) {
    if app.writes > 0 {
        say("Finishing up on GitHub…");
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        for cmd in std::mem::take(&mut app.cmds) {
            // A finished merge may still have its branch to delete.
            if let Cmd::Write(write) = cmd {
                let tx = tx.clone();
                std::thread::spawn(move || drop(tx.send(write())));
            }
        }
        if app.writes == 0 {
            return;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(msg) = rx.recv_timeout(left) else {
            say("Gave up waiting; check the PR on GitHub.");
            return;
        };
        let before = app.writes;
        app.status.clear();
        app.update(msg);
        if app.writes < before && app.status.starts_with("Error") {
            say(&app.status);
        }
    }
}

fn run_ui(cfg: Config) -> std::io::Result<App> {
    term::catch_signals();
    let caps = term::query_caps(env);
    style::set_profile(style::detect_profile(env));
    theme::set_light(caps.light);
    images::configure(caps.kitty, caps.cell_px);
    if !cfg.demo {
        std::thread::spawn(cache::prune_disk_caches);
    }

    let mut screen = term::Screen::open(&caps)?;
    let (tx, rx) = mpsc::channel();
    let mut input = term::Input::start(tx.clone());
    let mut app = App::new(cfg);
    let (w, h) = screen.size();
    app.update(Msg::Resize(w, h));
    app.start();

    let mut timers: BinaryHeap<Reverse<Timer>> = BinaryHeap::new();
    let mut seq = 0;
    let mut changed = true;
    let mut zone_read = false;
    let result = loop {
        for cmd in std::mem::take(&mut app.cmds) {
            match cmd {
                Cmd::After(d, msg) => {
                    seq += 1;
                    timers.push(Reverse(Timer(Instant::now() + d, seq, msg)));
                }
                Cmd::Task(task) => {
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        if let Some(msg) = task() {
                            let _ = tx.send(msg);
                        }
                    });
                }
                Cmd::Write(write) => {
                    let tx = tx.clone();
                    std::thread::spawn(move || drop(tx.send(write())));
                }
            }
        }
        if std::mem::take(&mut changed)
            && let Err(e) = screen.draw(&kitty::take_pending(), app.view())
        {
            break Err(e);
        }
        // The first local time reads the zone file: after the first frame, not on a key.
        if !std::mem::replace(&mut zone_read, true) {
            std::hint::black_box(chrono::Local::now());
        }
        // Wait for something to happen, then take everything already waiting,
        // so a burst of replies or key repeats draws one frame.
        let wait = timers.peek().map_or(Duration::from_secs(3600), |t| {
            t.0.0.saturating_duration_since(Instant::now())
        });
        let mut next = match rx.recv_timeout(wait) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break Ok(()),
        };
        let burst_ends = Instant::now() + Duration::from_millis(12);
        while let Some(mut msg) = next {
            // The terminal was someone else's meanwhile: send everything again.
            if let Msg::Resumed = msg {
                kitty::forget();
                let (w, h) = screen.size();
                msg = Msg::Resize(w, h);
            }
            if let Msg::Resize(w, h) = msg {
                screen.resize(w, h);
            }
            changed |= !app.is_superseded(&msg);
            app.update(msg);
            next = if app.quitting || Instant::now() > burst_ends {
                None
            } else {
                rx.try_recv().ok()
            };
        }
        while timers.peek().is_some_and(|t| t.0.0 <= Instant::now()) {
            if let Some(Reverse(Timer(_, _, msg))) = timers.pop() {
                changed |= !app.is_superseded(&msg);
                app.update(msg);
            }
        }
        if app.quitting {
            break Ok(());
        }
    };
    input.stop();
    drop(screen);
    term::release_signals();
    app.finish_install();
    finish_writes(&mut app, &tx, &rx);
    result.map(|()| app)
}
