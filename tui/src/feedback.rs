//! Feedback and stars for sup's own repo.

use sup_core::github::{self, SUP_REPO_SLUG, SUP_REPO_URL};

use crate::app::{App, Dialog, Msg, Res, text_err, write_private};
use crate::editor::Editor;
use crate::style::{bold, sty};
use crate::term::Key;
use crate::theme::theme;
use crate::{sys, ui, update};

const CATEGORIES: [&str; 3] = ["Bug", "Feature", "Feedback"];
const DETAIL_ROWS: usize = 8;

#[derive(Copy, Clone, PartialEq, Eq)]
enum Field {
    Category,
    Title,
    Details,
}

pub struct Feedback {
    category: usize,
    title: Editor,
    details: Editor,
    field: Field,
    pub sending: bool,
    err: Option<String>,
}

impl Default for Feedback {
    fn default() -> Feedback {
        Feedback {
            category: 2,
            title: Editor::default(),
            details: Editor::default(),
            field: Field::Title,
            sending: false,
            err: None,
        }
    }
}

impl App {
    /// Opens the dialog, with anything typed before it was last closed.
    pub fn open_feedback(&mut self) {
        self.status.clear();
        let draft = self.feedback_draft.take().unwrap_or_default();
        self.dialog = Some(Dialog::Feedback(draft));
    }

    pub fn handle_feedback_key(&mut self, key: Key) {
        let Some(Dialog::Feedback(f)) = &mut self.dialog else {
            return;
        };
        let name = key.name.as_str();
        if name == "esc" {
            if let Some(Dialog::Feedback(f)) = self.dialog.take() {
                self.feedback_draft = Some(f);
            }
            return;
        }
        if f.sending {
            return;
        }
        f.err = None;
        match (name, f.field) {
            ("ctrl+s" | "alt+enter", _) => self.send_feedback(),
            ("tab", Field::Category) => f.field = Field::Title,
            ("tab", Field::Title) => f.field = Field::Details,
            ("tab", Field::Details) => f.field = Field::Category,
            ("shift+tab", Field::Category) => f.field = Field::Details,
            ("shift+tab", Field::Title) => f.field = Field::Category,
            ("shift+tab", Field::Details) => f.field = Field::Title,
            ("left" | "h", Field::Category) => f.category = f.category.saturating_sub(1),
            ("right" | "l", Field::Category) => {
                f.category = (f.category + 1).min(CATEGORIES.len() - 1);
            }
            ("enter" | "down", Field::Category) => f.field = Field::Title,
            ("enter" | "down", Field::Title) => f.field = Field::Details,
            ("up", Field::Title) => f.field = Field::Category,
            (_, Field::Category) => {}
            (_, Field::Title) => match key.line_text() {
                Some(t) => f.title.insert(&t),
                None => f.title.edit(&key),
            },
            (_, Field::Details) => f.details.edit(&key),
        }
    }

    fn send_feedback(&mut self) {
        let Some(Dialog::Feedback(f)) = &mut self.dialog else {
            return;
        };
        let title = f.title.text().trim().to_string();
        if title.is_empty() {
            f.err = Some("Please enter a short summary".into());
            f.field = Field::Title;
            return;
        }
        if self.demo {
            self.dialog = None;
            self.status = "✓ Demo mode · feedback issue simulated".into();
            return;
        }
        f.sending = true;
        let (category, details) = (CATEGORIES[f.category], f.details.text());
        self.write(move || {
            // Tells these issues apart from the desktop app's.
            let version = format!("{} (terminal)", update::current_version());
            let r = github::create_sup_feedback_issue(&version, category, &title, &details);
            Msg::FeedbackSent(format!("{title}\n\n{details}"), text_err(r))
        });
        self.spin();
    }

    pub fn handle_feedback_sent(&mut self, text: String, r: Res<(u64, String)>) {
        // Closed with esc while it was being sent: then it's the draft.
        let open = match &mut self.dialog {
            Some(Dialog::Feedback(f)) => Some(f),
            _ => None,
        };
        let is_open = open.is_some();
        let Some(f) = open.or(self.feedback_draft.as_mut()) else {
            return;
        };
        f.sending = false;
        match r {
            Ok((number, url)) => {
                self.feedback_draft = None;
                if is_open {
                    self.dialog = None;
                }
                self.status =
                    format!("✓ Feedback submitted (#{number} in {SUP_REPO_SLUG}) · link copied");
                self.task(move || {
                    let _ = sys::copy(&url);
                    None
                });
            }
            Err(e) if is_open && !self.quitting => f.err = Some(e),
            Err(e) => {
                self.status = format!("Error: {e}");
                let path = github::cache_dir().join("last-feedback.md");
                if self.quitting && write_private(&path, &text).is_ok() {
                    self.status += &format!(" · your text is saved in {}", path.display());
                }
            }
        }
    }

    pub fn feedback_view(&self, f: &Feedback) -> Vec<String> {
        let th = theme();
        let color = th.branch_fg;
        let width = self.width.saturating_sub(8).clamp(30, 72);
        let label = |name: &str, field| {
            if f.field == field {
                bold(color).render(name)
            } else {
                ui::muted().render(name)
            }
        };
        let categories: Vec<String> = CATEGORIES
            .iter()
            .enumerate()
            .map(|(i, name)| {
                if i == f.category {
                    sty(th.branch_fg, th.branch_bg, true, false).render(&format!(" {name} "))
                } else {
                    ui::muted().render(&format!(" {name} "))
                }
            })
            .collect();
        let about = format!("Opens an issue in {SUP_REPO_SLUG}");
        let mut body = vec![
            bold(color).render("Send feedback"),
            ui::muted().render(&about),
            String::new(),
            format!(
                "{}  {}",
                label("Type", Field::Category),
                categories.join(" ")
            ),
            String::new(),
            label("Summary", Field::Title),
        ];
        body.extend(field(
            &f.title,
            f.field == Field::Title,
            "Short summary…",
            width,
            1,
            2,
        ));
        body.push(String::new());
        body.push(label("Details", Field::Details));
        let ask = "What happened, or what would make sup better?";
        let rows = self.height.saturating_sub(20).clamp(2, DETAIL_ROWS);
        body.extend(field(
            &f.details,
            f.field == Field::Details,
            ask,
            width,
            rows.min(4),
            rows,
        ));
        body.push(String::new());
        if let Some(e) = &f.err {
            body.push(ui::red().render(&crate::ansi::ellipsis(e, width)));
            body.push(String::new());
        }
        body.push(if f.sending {
            ui::orange().render(&format!("{} Sending…", self.spinner_frame()))
        } else {
            ui::button_row(
                ui::button("ctrl+s", color, "Submit"),
                "Close",
                "tab next field",
                width,
            )
        });
        ui::dialog(&body, color, width)
    }

    pub fn check_starred(&mut self) {
        self.task(|| github::check_sup_starred().ok().map(Msg::StarChecked));
    }

    pub fn star(&mut self) {
        if self.starred {
            self.status = format!("✓ You've already starred {SUP_REPO_SLUG} ★");
            return;
        }
        // Say so now; undone if GitHub refuses.
        self.starred = true;
        self.status = format!("✓ Starred {SUP_REPO_SLUG} ★");
        if !self.demo {
            self.write(|| Msg::StarSaved(text_err(github::star_sup_repo())));
        }
    }

    pub fn handle_star_saved(&mut self, r: Res<()>) {
        if r.is_ok() {
            return;
        }
        // Some tokens may not star; the browser still can.
        self.starred = false;
        self.status = format!("Opened {SUP_REPO_SLUG} to star on GitHub");
        self.task(|| {
            let _ = sys::open_url(SUP_REPO_URL);
            None
        });
    }
}

/// An editor's visible rows: `min` to `max` of them, around the cursor.
fn field(
    ed: &Editor,
    focused: bool,
    hint: &str,
    width: usize,
    min: usize,
    max: usize,
) -> Vec<String> {
    let mut lines = if focused || !ed.is_empty() {
        let (mut lines, at) = ed.lines(width, focused);
        lines.drain(..(at + 1).saturating_sub(max));
        lines
    } else {
        vec![String::new()]
    };
    if ed.is_empty() {
        lines[0] += &ui::muted().render(hint);
    }
    lines.truncate(max);
    lines.resize(lines.len().max(min), String::new());
    lines
}
