//! The help screen and the command palette, both built from one list of keys.

use std::time::Duration;

use sup_core::github::{SUP_REPO_SLUG, has_oauth_token};
use sup_core::model::PR;
use sup_core::sort::SortColumn;

use crate::ansi::{self, fit, pad, spaces};
use crate::app::{App, Msg, clip};
use crate::detail::Tab;
use crate::style::{Painter, bold, fg, idx, rounded_box, sty};
use crate::term::Key;
use crate::theme::theme;
use crate::ui::{self, NONE};

type Section = (&'static str, &'static [(&'static str, &'static str)]);

const LIST_KEYS: &[Section] = &[
    (
        "Navigation",
        &[
            ("j / ↓", "Move down"),
            ("k / ↑", "Move up"),
            ("g / G", "Top / bottom"),
            ("space", "Toggle preview pane"),
            ("ctrl+d / u", "Scroll preview"),
        ],
    ),
    (
        "Filter",
        &[
            ("/", "Open filter (preview closed)"),
            ("s / S", "Cycle status (fwd / back)"),
            ("p / P", "Cycle repo (fwd / back)"),
            ("#repo", "Filter by repo"),
            ("@user", "Filter by reviewer"),
            ("!user", "Filter by author"),
            ("a", "My PRs"),
            ("r", "My reviews"),
        ],
    ),
    (
        "Actions",
        &[
            ("Enter", "Open PR view"),
            ("m", "Merge PR"),
            ("d", "Open the PR's diff"),
            ("A", "Approve"),
            ("D", "Request changes"),
            ("M", "Comment"),
            ("o", "Open in browser"),
            ("O", "Open all listed PRs in browser"),
            ("c", "Copy PR link"),
            ("W", "Convert to draft / mark ready"),
            ("X", "Close PR"),
        ],
    ),
    (
        "Other",
        &[
            ("R", "Refresh PR list"),
            ("?", "Toggle this help"),
            ("ctrl+k", "Command palette"),
            ("esc", "Clear filter (or quit)"),
            ("q", "Quit"),
        ],
    ),
];

const DETAIL_KEYS: &[Section] = &[
    (
        "Navigation",
        &[
            ("j / k", "Scroll down / up"),
            ("ctrl+d / u", "Half page down / up"),
            ("space / ctrl+b", "Page down / up"),
            ("g / G", "Top / bottom"),
            ("tab / S-tab", "Next / previous tab"),
            ("1-4", "Jump to tab"),
            ("[ / ]", "Previous / next file or item"),
            ("n / N", "Next / prev comment or match"),
            ("/", "Search"),
        ],
    ),
    (
        "Files tab",
        &[
            ("d", "Go to the Files tab"),
            ("s", "Cycle layout (auto / split / unified)"),
            ("w", "Toggle line wrap"),
            ("x", "Collapse / expand file"),
        ],
    ),
    (
        "Actions",
        &[
            ("i", "View images full size"),
            ("m", "Merge PR"),
            ("r", "Edit reviewers"),
            ("A", "Approve"),
            ("D", "Request changes"),
            ("M", "Comment"),
            ("o", "Open in browser"),
            ("c", "Copy PR link"),
            ("W", "Convert to draft / mark ready"),
            ("X", "Close PR"),
            ("R", "Refresh PR"),
        ],
    ),
    (
        "Other",
        &[
            ("?", "Toggle this help"),
            ("ctrl+k", "Command palette"),
            ("esc / q", "Clear search, or back to list"),
            ("ctrl+c", "Quit"),
        ],
    ),
];

/// The key press a help entry stands for; entries covering several keys have none.
fn key_for(label: &str) -> Option<Key> {
    match label {
        "Enter" => Some(Key::named("enter")),
        "esc" | "ctrl+c" => Some(Key::named(label)),
        "space" => Some(Key::typed(' ')),
        _ => {
            let mut chars = label.chars();
            let c = chars.next()?;
            chars.next().is_none().then(|| Key::typed(c))
        }
    }
}

const FRAMES: usize = 6;

#[derive(Default)]
pub struct Palette {
    query: String,
    cursor: usize,
    /// The PR when the palette opened; a refresh may move the cursor since.
    pr: Option<PR>,
    /// Whether there's a browser login to sign out of.
    can_sign_out: bool,
    /// Frames of the opening unfold shown so far.
    frame: usize,
}

impl Palette {
    pub const FRAME: Duration = Duration::from_millis(16);

    /// Advances the opening animation; false once it's done.
    pub fn step(&mut self) -> bool {
        self.frame = (self.frame + 1).min(FRAMES);
        self.frame < FRAMES
    }
}

struct Command {
    key: &'static str,
    desc: String,
    section: &'static str,
    msg: Msg,
}

/// Paints the first match of `q` in `s`, ignoring case.
fn highlight(s: &str, q: &str, base: &Painter, hit: &Painter) -> String {
    let lower = s.to_lowercase();
    match lower.find(q) {
        // Lowercasing can change byte lengths outside ASCII; then skip the highlight.
        Some(i) if !q.is_empty() && lower.len() == s.len() && s.is_char_boundary(i) => {
            let j = i + q.len();
            if !s.is_char_boundary(j) {
                return base.render(s);
            }
            base.render(&s[..i]) + &hit.render(&s[i..j]) + &base.render(&s[j..])
        }
        _ => base.render(s),
    }
}

impl App {
    fn key_sections(&self) -> &'static [Section] {
        if self.detail.is_some() {
            DETAIL_KEYS
        } else {
            LIST_KEYS
        }
    }

    pub fn open_palette(&mut self) {
        self.help = false;
        self.palette = Some(Palette {
            pr: self.current_pr().cloned(),
            can_sign_out: !self.demo && !self.signed_out && has_oauth_token(),
            ..Palette::default()
        });
        self.after(Palette::FRAME, Msg::PaletteTick);
    }

    /// Whether a prompt owns typed keys, so ctrl+k stays with it.
    pub fn typing(&self) -> bool {
        self.filter_mode
            || self.dialog.is_some()
            || self.confirm.is_some()
            || self.merge.is_some()
            || self.comment.is_some()
            || self
                .detail
                .as_ref()
                .is_some_and(|v| v.picker.is_some() || v.typing_search())
    }

    fn commands(&self, query: &str) -> Vec<Command> {
        let q = query.to_lowercase();
        let hit = |s: &str| s.to_lowercase().contains(&q);
        let mut out = Vec::new();
        let sections = self.key_sections();
        let actions_first = sections
            .iter()
            .filter(|s| s.0 == "Actions")
            .chain(sections.iter().filter(|s| s.0 != "Actions"));
        for &(section, keys) in actions_first {
            for &(key, desc) in keys {
                if let Some(k) = key_for(key)
                    && hit(&format!("{desc} {section}"))
                {
                    out.push(Command {
                        key,
                        desc: desc.to_string(),
                        section,
                        msg: Msg::Key(k),
                    });
                }
            }
            // Only here: it's too disruptive for a single key.
            if section == "Actions"
                && let Some(pr) = self.palette.as_ref().and_then(|p| p.pr.clone())
            {
                let mut add = |desc: &str, msg| {
                    if hit(&format!("{desc} actions")) {
                        out.push(Command {
                            key: "",
                            desc: desc.into(),
                            section,
                            msg,
                        });
                    }
                };
                if self.detail.is_some() && !self.runs_to_approve(&pr).is_empty() {
                    add(
                        "Approve workflows to run",
                        Msg::ConfirmWorkflows(pr.clone()),
                    );
                }
                add("Copy PR title", Msg::CopyTitle(pr.clone()));
                add("Checkout PR", Msg::Checkout(pr));
            }
        }
        if self.detail.is_some() {
            for (key, tab) in ["1", "2", "3", "4"].into_iter().zip(Tab::ALL) {
                let desc = format!("Go to {}", tab.name());
                if let Some(k) = key_for(key).filter(|_| hit(&format!("{desc} tabs"))) {
                    out.push(Command {
                        key,
                        desc,
                        section: "Tabs",
                        msg: Msg::Key(k),
                    });
                }
            }
        }
        // Ahead of sorting, so typing "update" doesn't land on "Sort by updated".
        out.extend(self.sup_commands(&hit));
        if self.detail.is_some() {
            return out;
        }
        for (i, col) in SortColumn::ALL.into_iter().enumerate() {
            let mut desc = format!("Sort by {}", col.name());
            if col == self.sort.by {
                desc += " (reverse)";
            }
            if hit(&format!("{desc} sort")) {
                out.push(Command {
                    key: "",
                    desc,
                    section: "Sort",
                    msg: Msg::Sort(i),
                });
            }
        }
        let jump = |desc: String, to| Command {
            key: "",
            desc,
            section: "Repos",
            msg: Msg::RepoJump(to),
        };
        let mut repos: Vec<Command> = self
            .filter
            .repos
            .iter()
            .enumerate()
            .filter(|(_, r)| hit(&format!("{r} repos")))
            .map(|(i, r)| jump(r.clone(), Some(i)))
            .collect();
        if self.filter.repo_filter_index.is_some() && hit("all repos") {
            repos.push(jump("All repos".into(), None));
        }
        // Typing lists repos first, so ctrl+k, a few letters, enter jumps to one.
        if q.is_empty() {
            out.extend(repos);
            out
        } else {
            repos.extend(out);
            repos
        }
    }

    /// Commands about sup itself, the same everywhere.
    fn sup_commands(&self, hit: &dyn Fn(&str) -> bool) -> Vec<Command> {
        let update = match &self.update_tag {
            Some(tag) => format!("Check for updates… ({tag} available)"),
            None => "Check for updates…".into(),
        };
        let star = if self.starred {
            format!("Starred {SUP_REPO_SLUG} ★")
        } else {
            format!("Star {SUP_REPO_SLUG} on GitHub ★")
        };
        let mut all = vec![
            ("Sup", update, Msg::OpenUpdate),
            ("Sup", "Send feedback…".into(), Msg::OpenFeedback),
            ("Sup", star, Msg::Star),
        ];
        if self.signed_out {
            all.push(("Account", "Sign in to GitHub…".into(), Msg::OpenSignIn));
        } else if self.palette.as_ref().is_some_and(|p| p.can_sign_out) {
            all.push(("Account", "Sign out of GitHub".into(), Msg::SignOut));
        }
        all.into_iter()
            .filter(|(section, desc, _)| hit(&format!("{desc} {section}")))
            .map(|(section, desc, msg)| Command {
                key: "",
                desc,
                section,
                msg,
            })
            .collect()
    }

    pub fn handle_palette_key(&mut self, key: Key) {
        let Some(p) = &self.palette else { return };
        let mut commands = self.commands(&p.query);
        let count = commands.len();
        let Some(p) = &mut self.palette else { return };
        match key.name.as_str() {
            "esc" | "ctrl+k" => self.palette = None,
            "enter" => {
                let at = p.cursor;
                self.palette = None;
                if at < count {
                    // As if its key had been pressed.
                    self.update(commands.swap_remove(at).msg);
                }
            }
            "up" | "ctrl+p" => p.cursor = p.cursor.saturating_sub(1),
            "down" | "ctrl+n" | "ctrl+j" => p.cursor = (p.cursor + 1).min(count.saturating_sub(1)),
            "ctrl+u" => {
                p.query.clear();
                p.cursor = 0;
            }
            "backspace" | "ctrl+h" => {
                p.query.pop();
                p.cursor = 0;
            }
            _ => {
                if let Some(t) = key.line_text() {
                    p.query.push_str(&t);
                    p.cursor = 0;
                }
            }
        }
    }

    /// Near the top, so the box doesn't move as it unfolds.
    pub fn palette_top(&self) -> usize {
        (self.height / 6).max(1)
    }

    pub fn palette_view(&self) -> Vec<String> {
        let Some(p) = &self.palette else {
            return Vec::new();
        };
        let th = theme();
        let q = p.query.to_lowercase();
        let width = self.width.saturating_sub(4).clamp(30, 64);
        let inner = width - 2;
        let list_h = self
            .height
            .saturating_sub(self.palette_top() + 6)
            .clamp(3, 14);
        let bs = fg(th.border);
        let side = bs.render("│");
        let (text, muted) = (ui::text(), ui::muted());
        let accent = bold(th.accent);
        let row = |s: &str| format!("{side}{}{side}", fit(s, inner));
        let rule = bs.render(&format!("├{}┤", "─".repeat(inner)));

        let commands = self.commands(&p.query);
        let mut lines = Vec::new();
        let mut selected = 0;
        let mut section = "";
        for (i, c) in commands.iter().enumerate() {
            let starts_section = c.section != section;
            if starts_section {
                section = c.section;
                let name = section.to_uppercase();
                lines.push(format!("  {}", bold(th.muted).render(&name)));
            }
            let cap = if c.key.is_empty() {
                String::new()
            } else {
                ui::chip(c.key, th.text, th.chip_bg)
            };
            let room = inner - 4 - ansi::width(&cap);
            let desc = clip(&c.desc, room);
            let gap = spaces(room - ansi::width(&desc) + 1);
            if i == p.cursor {
                // Keep the section's title in view with its first command.
                selected = lines.len();
                let on = |c, bold| sty(c, th.branch_bg, bold, false);
                lines.push(format!(
                    "{}{}{}{cap}{}",
                    on(th.branch_fg, false).render("▌ "),
                    highlight(&desc, &q, on(th.text, true), on(th.accent, true)),
                    on(NONE, false).render(&gap),
                    on(NONE, false).render(" ")
                ));
            } else {
                let desc = highlight(&desc, &q, text, accent);
                lines.push(format!("  {desc}{gap}{cap} "));
            }
        }
        if commands.is_empty() {
            let none = format!("No commands match “{}”", p.query);
            lines = vec![String::new(), format!("  {}", muted.render(&none))];
        }
        let top = (selected + 1).saturating_sub(list_h);

        // Unfolds with an ease-out: most of the height lands in the first frames.
        let t = 1.0 - p.frame as f64 / FRAMES as f64;
        let shown = (list_h as f64 * (1.0 - t * t * t)).ceil() as usize;

        const TITLE: &str = " Commands ";
        let mut out = vec![format!(
            "{}{}{}",
            bs.render("╭─"),
            accent.render(TITLE),
            bs.render(&format!("{}╮", "─".repeat(inner - 1 - TITLE.len())))
        )];
        let input = if p.query.is_empty() {
            accent.render("▏") + &muted.render("Search commands…")
        } else {
            text.render(&p.query) + &accent.render("▏")
        };
        out.push(row(&format!(" {} {input}", accent.render("❯"))));
        out.push(rule.clone());
        let blank = String::new();
        for i in 0..shown {
            out.push(row(lines.get(top + i).unwrap_or(&blank)));
        }
        let hints = [("↑↓", " select  "), ("↵", " run  "), ("esc", " close ")]
            .map(|(k, what)| text.render(k) + &muted.render(what))
            .concat();
        let count = muted.render(&format!(
            " {}",
            crate::app::plural(commands.len(), "command")
        ));
        let gap = inner.saturating_sub(ansi::width(&count) + ansi::width(&hints));
        out.push(rule);
        out.push(row(&format!("{count}{}{hints}", spaces(gap))));
        out.push(bs.render(&format!("╰{}╯", "─".repeat(inner))));
        out
    }

    pub fn open_help(&mut self) {
        self.help = true;
        self.help_scroll = 0;
    }

    /// Scrolls the help when it's taller than the screen.
    pub fn scroll_help(&mut self, by: isize) {
        let max = self.help_body().len().saturating_sub(self.help_room());
        self.help_scroll = self.help_scroll.saturating_add_signed(by).min(max);
    }

    /// Rows for keys: the screen less the border, title and footer.
    fn help_room(&self) -> usize {
        self.height.saturating_sub(6).max(1)
    }

    /// The keys in two columns, or one when they don't fit side by side.
    fn help_body(&self) -> Vec<String> {
        let sections = self.key_sections();
        let column = |sections: &[Section]| {
            let keys = sections.iter().flat_map(|s| s.1);
            let key_w = keys.map(|(k, _)| ansi::width(k)).max().unwrap_or(0) + 2;
            let mut out = Vec::new();
            for (i, (title, keys)) in sections.iter().enumerate() {
                if i > 0 {
                    out.push(String::new());
                }
                out.push(bold(idx(141)).render(title));
                for (key, desc) in *keys {
                    out.push(fg(idx(220)).render(&pad(key, key_w)) + &fg(idx(252)).render(desc));
                }
            }
            out
        };
        let widest = |c: &[String]| c.iter().map(|l| ansi::width(l)).max().unwrap_or(0);
        let (left, right) = (column(&sections[..2]), column(&sections[2..]));
        let left_w = widest(&left);
        // Six more for the border and padding.
        if left_w + 4 + widest(&right) + 6 > self.width {
            return column(sections);
        }
        let blank = String::new();
        (0..left.len().max(right.len()))
            .map(|i| {
                format!(
                    "{}    {}",
                    fit(left.get(i).unwrap_or(&blank), left_w),
                    right.get(i).unwrap_or(&blank)
                )
            })
            .collect()
    }

    pub fn help_view(&self) -> Vec<String> {
        let mut body = self.help_body();
        let width = body.iter().map(|l| ansi::width(l)).max().unwrap_or(0);
        let fits = body.len() + 8 <= self.height;
        let close = if fits {
            "? · esc · q to close"
        } else {
            let end = (self.help_scroll + self.help_room()).min(body.len());
            body = body.drain(self.help_scroll.min(end)..end).collect();
            "j / k to scroll · esc to close"
        };
        let mut lines = vec![bold(idx(205)).render("Keybindings"), String::new()];
        lines.append(&mut body);
        lines.push(String::new());
        lines.push(fg(idx(240)).render(close));
        rounded_box(&lines, idx(141), usize::from(fits), 2, Some(width + 4))
    }
}
