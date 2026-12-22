//! Signing in to GitHub from the browser, for when there's no usable token.

use std::time::{Duration, Instant};

use sup_core::cache;
use sup_core::github::{self, DeviceFlowStart, DevicePollResult, MetaCache};

use crate::app::{App, Dialog, Msg, Res, text_err};
use crate::style::bold;
use crate::term::Key;
use crate::theme::theme;
use crate::{sys, ui};

const EXPIRED: &str = "The code expired. Press enter for a new one.";

pub enum SignIn {
    /// Waiting for the user to start, with the reason if an attempt failed.
    Prompt(Option<String>),
    Requesting,
    Waiting {
        flow: DeviceFlowStart,
        interval: u64,
        until: Instant,
    },
    /// Trying the `gh` login instead.
    CheckingGh,
    /// Signed in; finding out who and which orgs.
    Loading,
}

pub enum SignInStep {
    Started(Res<DeviceFlowStart>),
    Poll,
    Polled(DevicePollResult),
    Gh(Res<()>),
    Viewer(Res<(String, Vec<String>)>),
}

/// Whether an error means there's no usable GitHub login.
pub fn needs_sign_in(err: &str) -> bool {
    github::classify_gh_error(err).is_some()
        || err.contains("Bad credentials")
        || err.contains("graphql 401")
}

impl App {
    pub fn open_sign_in(&mut self) {
        self.sign_in_id += 1;
        self.dialog = Some(Dialog::SignIn(SignIn::Prompt(None)));
    }

    /// The login stopped working. Asks for a new one unless something is being typed.
    pub fn lost_login(&mut self) {
        let was = std::mem::replace(&mut self.signed_out, true);
        // The rest of this refresh would fail the same way, and is ignored.
        self.refreshing = false;
        self.loading = false;
        if !was {
            self.status = "Error: your GitHub login stopped working · R to sign in".into();
        }
        if !was && !self.typing() && self.palette.is_none() && !self.help {
            self.open_sign_in();
        }
    }

    /// Forgets the browser login and everything it loaded.
    pub fn sign_out(&mut self) {
        github::sign_out_oauth();
        // The next login may be someone else's; these would show before it refreshes.
        for path in [cache::prs_cache_path(), cache::meta_cache_path()] {
            let _ = std::fs::remove_file(path);
        }
        self.signed_out = true;
        self.clear_session();
        self.err = Some("not signed in to GitHub".into());
        self.status = "✓ Signed out of GitHub".into();
        self.open_sign_in();
    }

    fn set_sign_in(&mut self, s: SignIn) {
        self.dialog = Some(Dialog::SignIn(s));
        self.spin();
    }

    pub fn handle_sign_in_key(&mut self, key: &Key) {
        let Some(Dialog::SignIn(s)) = &self.dialog else {
            return;
        };
        let id = self.sign_in_id;
        match (key.name.as_str(), s) {
            ("enter", SignIn::Prompt(_)) => {
                self.set_sign_in(SignIn::Requesting);
                self.task(move || {
                    let r = text_err(github::start_device_flow());
                    Some(Msg::SignIn(id, SignInStep::Started(r)))
                });
            }
            ("r" | "R", SignIn::Prompt(_)) => {
                self.set_sign_in(SignIn::CheckingGh);
                self.task(move || {
                    let r = text_err(github::load_gh_token().map(drop));
                    Some(Msg::SignIn(id, SignInStep::Gh(r)))
                });
            }
            ("enter" | "o", SignIn::Waiting { flow, .. }) => self.open_sign_in_page(flow.clone()),
            ("c", SignIn::Waiting { flow, .. }) => {
                let _ = sys::copy(&flow.user_code);
            }
            ("esc" | "q", SignIn::Prompt(_)) => {
                self.dialog = None;
                // Nothing to go back to.
                self.quitting = self.prs.is_empty();
            }
            // Ends the attempt; replies to it are ignored from here.
            ("esc", _) => self.open_sign_in(),
            _ => {}
        }
    }

    /// Copies the code and opens GitHub's page to paste it into.
    fn open_sign_in_page(&mut self, flow: DeviceFlowStart) {
        // Here, not on the thread: it may write to the terminal.
        let _ = sys::copy(&flow.user_code);
        self.task(move || {
            let _ = sys::open_url_in_front(&flow.verification_uri);
            None
        });
    }

    pub fn handle_sign_in(&mut self, id: u64, step: SignInStep) {
        if id != self.sign_in_id {
            return;
        }
        let failed = |e: String| SignIn::Prompt(Some(e));
        match step {
            SignInStep::Started(Err(e)) => self.set_sign_in(failed(e)),
            SignInStep::Started(Ok(mut flow)) => {
                // Both are printed to the terminal.
                flow.user_code = github::strip_controls(&flow.user_code);
                flow.verification_uri = github::strip_controls(&flow.verification_uri);
                let interval = flow.interval.max(5);
                self.open_sign_in_page(flow.clone());
                self.set_sign_in(SignIn::Waiting {
                    until: Instant::now() + Duration::from_secs(flow.expires_in),
                    interval,
                    flow,
                });
                self.poll_sign_in_after(interval);
            }
            SignInStep::Poll => {
                let Some(Dialog::SignIn(SignIn::Waiting { flow, until, .. })) = &self.dialog else {
                    return;
                };
                if Instant::now() >= *until {
                    return self.set_sign_in(failed(EXPIRED.into()));
                }
                let code = flow.device_code.clone();
                self.task(move || {
                    let r = github::poll_device_flow(&code);
                    Some(Msg::SignIn(id, SignInStep::Polled(r)))
                });
            }
            SignInStep::Polled(r) => {
                let Some(Dialog::SignIn(SignIn::Waiting { interval, .. })) = &mut self.dialog
                else {
                    return;
                };
                match r {
                    DevicePollResult::Pending => {
                        let secs = *interval;
                        self.poll_sign_in_after(secs);
                    }
                    DevicePollResult::SlowDown(secs) => {
                        *interval = secs.max(*interval + 5);
                        let secs = *interval;
                        self.poll_sign_in_after(secs);
                    }
                    DevicePollResult::Authorized(_) => self.load_viewer(),
                    DevicePollResult::Expired => self.set_sign_in(failed(EXPIRED.into())),
                    DevicePollResult::Denied => {
                        self.set_sign_in(failed("Sign-in was cancelled on GitHub.".into()));
                    }
                    DevicePollResult::Error(e) => {
                        self.set_sign_in(failed(github::strip_controls(&e)));
                    }
                }
            }
            SignInStep::Gh(Ok(())) => self.load_viewer(),
            SignInStep::Gh(Err(e)) => self.set_sign_in(failed(e)),
            SignInStep::Viewer(Err(e)) => self.set_sign_in(failed(e)),
            SignInStep::Viewer(Ok((user, orgs))) => {
                self.dialog = None;
                self.signed_in(user, orgs);
                self.status = "✓ Signed in to GitHub".into();
            }
        }
    }

    fn poll_sign_in_after(&mut self, secs: u64) {
        let msg = Msg::SignIn(self.sign_in_id, SignInStep::Poll);
        self.after(Duration::from_secs(secs), msg);
    }

    fn load_viewer(&mut self) {
        let id = self.sign_in_id;
        self.set_sign_in(SignIn::Loading);
        self.task(move || {
            let r = text_err(github::fetch_viewer());
            if let Ok((user, orgs)) = &r {
                cache::save_cached_meta(&MetaCache {
                    orgs: orgs.clone(),
                    current_user: user.clone(),
                });
            }
            Some(Msg::SignIn(id, SignInStep::Viewer(r)))
        });
    }

    pub fn sign_in_view(&self, s: &SignIn) -> Vec<String> {
        let color = theme().branch_fg;
        let width = self.width.saturating_sub(8).clamp(30, 60);
        let (text, muted) = (ui::text(), ui::muted());
        let busy = |what: &str| ui::orange().render(&format!("{} {what}", self.spinner_frame()));
        let mut body = vec![bold(color).render("Sign in to GitHub"), String::new()];
        let mut wrapped = |s: &str, paint: &crate::style::Painter| {
            body.extend(ui::wrap(s, width).iter().map(|l| paint.render(l)));
        };
        let buttons = match s {
            SignIn::Prompt(err) => {
                wrapped(
                    "Connect your GitHub account in your browser to view, review and merge \
                     pull requests.",
                    text,
                );
                if let Some(e) = err {
                    wrapped(" ", text);
                    wrapped(e, ui::red());
                }
                wrapped(" ", text);
                wrapped("Already signed in with gh? Press r to use that.", muted);
                let cancel = if self.prs.is_empty() { "Quit" } else { "Close" };
                ui::button_row(ui::button("enter", color, "Sign in"), cancel, "", width)
            }
            SignIn::Waiting { flow, .. } => {
                wrapped("Enter this code on GitHub (it's on your clipboard):", text);
                body.push(String::new());
                let code = ui::chip(&flow.user_code, theme().branch_fg, theme().branch_bg);
                body.push(code);
                body.push(String::new());
                body.push(ui::path().render(&flow.verification_uri));
                body.push(String::new());
                body.push(busy("Waiting for GitHub…"));
                ui::button_row(
                    ui::button("enter", color, "Open the page again"),
                    "Cancel",
                    "c copy code",
                    width,
                )
            }
            SignIn::Requesting | SignIn::CheckingGh | SignIn::Loading => {
                body.push(busy(match s {
                    SignIn::Requesting => "Asking GitHub for a code…",
                    SignIn::CheckingGh => "Checking the GitHub CLI…",
                    _ => "Signed in. Loading your account…",
                }));
                ui::cancel_button("Cancel")
            }
        };
        body.push(String::new());
        body.push(buttons);
        ui::dialog(&body, color, width)
    }
}
