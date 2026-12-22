//! The update dialog: check, install, restart.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use sup_core::github::format_byte_size;

use crate::app::{App, Dialog, Msg, Res, text_err};
use crate::markdown::markdown_lines;
use crate::style::{bold, fg};
use crate::term::Key;
use crate::theme::theme;
use crate::update::{self, Found, Progress, Release};
use crate::{ansi, sys, ui};

const NOTE_ROWS: usize = 8;

/// Kept while the dialog is closed, so an install carries on behind it.
#[derive(Default)]
pub enum Update {
    #[default]
    Idle,
    Checking,
    UpToDate,
    /// The release, and why it can't be installed from here.
    Available(Release, Option<String>),
    Installing(Release, Arc<Progress>),
    Installed(String, PathBuf),
    Failed(String),
}

impl App {
    /// Shows an install that's under way or done, else checks again.
    pub fn open_update(&mut self) {
        self.status.clear();
        self.dialog = Some(Dialog::Update);
        self.spin();
        if matches!(
            self.update,
            Update::Installing(..) | Update::Installed(..) | Update::Checking
        ) {
            return;
        }
        if self.demo {
            self.update = Update::Available(Release::demo(), None);
            return;
        }
        self.update = Update::Checking;
        self.task(|| Some(Msg::UpdateChecked(text_err(update::check_now()))));
    }

    pub fn handle_update_checked(&mut self, r: Res<Found>) {
        self.update = match r {
            Ok(None) => {
                self.set_update_hint(None);
                Update::UpToDate
            }
            Ok(Some((release, problem))) => {
                self.set_update_hint(Some(release.tag.clone()));
                Update::Available(release, problem)
            }
            Err(e) => Update::Failed(e),
        };
    }

    /// The footer's hint and the palette's label.
    pub fn set_update_hint(&mut self, tag: Option<String>) {
        self.update_hint = tag
            .as_ref()
            .map(|tag| format!("sup {tag} available · sup update"))
            .unwrap_or_default();
        self.update_tag = tag;
    }

    pub fn handle_update_key(&mut self, key: &Key) {
        let name = key.name.as_str();
        if matches!(name, "esc" | "q") {
            self.dialog = None;
            return;
        }
        match (&self.update, name) {
            (Update::UpToDate, "enter") => self.dialog = None,
            (Update::Failed(_), "enter") => self.open_update(),
            (Update::Available(release, None), "enter") => {
                let release = release.clone();
                self.start_install(release);
            }
            (Update::Available(release, _), "o") => {
                self.status = sys::open_url(&release.url()).err().unwrap_or_default();
            }
            (Update::Available(release, _), "s") => {
                let tag = release.tag.clone();
                self.status = format!("✓ Skipping {tag}");
                self.dialog = None;
                self.set_update_hint(None);
                if !self.demo {
                    update::skip_release(&tag);
                }
            }
            (Update::Installing(_, progress), "c") if progress.cancel() => {
                self.dialog = None;
                self.status = "Update cancelled".into();
            }
            (Update::Installed(_, exe), "enter") => {
                self.restart = Some(exe.clone());
                self.quitting = true;
            }
            _ => {}
        }
    }

    /// Lets a file replacement that has begun finish before sup exits.
    pub fn finish_install(&self) {
        if let Update::Installing(_, p) = &self.update {
            p.cancel();
            let give_up = Instant::now() + Duration::from_secs(5);
            while p.installing() && Instant::now() < give_up {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn start_install(&mut self, release: Release) {
        if self.demo {
            self.dialog = None;
            self.status = "✓ Demo mode · update simulated".into();
            return;
        }
        let progress = Arc::new(Progress::default());
        self.update = Update::Installing(release.clone(), progress.clone());
        self.spin();
        self.task(move || {
            let r = text_err(update::install_now(&release, &progress));
            Some(Msg::UpdateInstalled(release.tag, r))
        });
    }

    pub fn handle_update_installed(&mut self, tag: String, r: Res<PathBuf>) {
        let cancelled = matches!(&self.update, Update::Installing(_, p) if p.cancelled());
        let shown = matches!(self.dialog, Some(Dialog::Update));
        match r {
            Ok(exe) => {
                self.set_update_hint(None);
                if !shown {
                    self.status = format!("✓ Updated to {tag} · restart sup to use it");
                }
                self.update = Update::Installed(tag, exe);
            }
            Err(_) if cancelled => {
                self.update = Update::Idle;
                // Opened again meanwhile: start over with a check.
                if shown {
                    self.open_update();
                }
            }
            Err(e) => {
                if !shown {
                    self.status = format!("Error updating sup: {e}");
                }
                self.update = Update::Failed(e);
            }
        }
    }

    pub fn update_view(&self) -> Vec<String> {
        let th = theme();
        let color = th.branch_fg;
        let width = self.width.saturating_sub(8).clamp(30, 64);
        let (text, muted) = (ui::text(), ui::muted());
        let current = update::current_version();
        let busy = |what: &str| ui::orange().render(&format!("{} {what}", self.spinner_frame()));
        let titled = |title: &str| vec![bold(color).render(title), String::new()];
        let (mut body, buttons) = match &self.update {
            Update::Idle | Update::Checking => (
                [titled("Check for updates"), vec![busy("Asking GitHub…")]].concat(),
                ui::cancel_button("Close"),
            ),
            Update::UpToDate => (
                [
                    titled("sup is up to date"),
                    vec![text.render(&format!("Version {current} is the latest release."))],
                ]
                .concat(),
                ui::cancel_button("Close"),
            ),
            Update::Available(release, problem) => {
                let mut body = titled(&format!("sup {} is available", release.tag));
                body.push(muted.render(&format!("You're on {current}.")));
                let notes = markdown_lines(&release.notes, width);
                let notes: Vec<_> = notes
                    .iter()
                    .filter(|l| !ansi::strip(l).trim().is_empty())
                    .collect();
                if !notes.is_empty() {
                    body.push(String::new());
                }
                let room = self.height.saturating_sub(18).clamp(1, NOTE_ROWS);
                body.extend(notes.iter().take(room).map(|l| l.to_string()));
                if notes.len() > room {
                    body.push(muted.render("… o for the full notes"));
                }
                let buttons = match problem {
                    None => ui::button_row(
                        ui::button("enter", color, "Install"),
                        "Later",
                        "s skip this version",
                        width,
                    ),
                    Some(why) => {
                        body.push(String::new());
                        for line in why.lines().flat_map(|l| ui::wrap(l, width)) {
                            body.push(ui::orange().render(&line));
                        }
                        ui::button_row(
                            ui::button("o", color, "Open release"),
                            "Later",
                            "s skip this version",
                            width,
                        )
                    }
                };
                (body, buttons)
            }
            Update::Installing(release, p) => {
                let mut body = titled(&format!("Updating to {}", release.tag));
                let (done, total) = (p.done.load(Relaxed), p.total.load(Relaxed));
                if p.cancelled() {
                    body.push(busy("Cancelling…"));
                    (body, ui::cancel_button("Hide"))
                } else if p.installing() {
                    body.push(busy("Installing…"));
                    (body, ui::cancel_button("Hide"))
                } else {
                    let filled = (done * width as u64)
                        .checked_div(total)
                        .map_or(0, |n| (n as usize).min(width));
                    body.push(
                        fg(color).render(&"━".repeat(filled))
                            + &fg(th.border).render(&"━".repeat(width - filled)),
                    );
                    let size = match total {
                        0 => format_byte_size(done),
                        _ => format!("{} of {}", format_byte_size(done), format_byte_size(total)),
                    };
                    body.push(busy(&format!("Downloading · {size}")));
                    (
                        body,
                        ui::button_row(ui::button("c", color, "Cancel update"), "Hide", "", width),
                    )
                }
            }
            Update::Installed(tag, _) => (
                [
                    titled(&format!("sup {tag} is installed")),
                    vec![text.render("Restart to start using it.")],
                ]
                .concat(),
                ui::button_row(
                    ui::button("enter", color, "Restart now"),
                    "Later",
                    "",
                    width,
                ),
            ),
            Update::Failed(e) => {
                let mut body = titled("Couldn't update sup");
                body.extend(ui::wrap(e, width).iter().map(|l| ui::red().render(l)));
                (
                    body,
                    ui::button_row(ui::button("enter", color, "Try again"), "Close", "", width),
                )
            }
        };
        body.push(String::new());
        body.push(buttons);
        ui::dialog(&body, color, width)
    }
}
