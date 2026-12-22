//! The merge dialog: which methods and options GitHub allows, and what blocks a merge.

use sup_core::github;
use sup_core::model::{PR, PrDetail};

use crate::ansi::ellipsis;
use crate::app::{App, Done, Msg, text_err};
use crate::style::{bold, fg};
use crate::term::Key;
use crate::theme::theme;
use crate::{demo, ui};

/// GitHub's merge button options: id and label.
const METHODS: [(&str, &str); 3] = [
    ("SQUASH", "Squash and merge"),
    ("MERGE", "Create a merge commit"),
    ("REBASE", "Rebase and merge"),
];

type Method = (&'static str, &'static str);

/// Holds only choices. What's allowed is read from the PR each time, so the
/// dialog works while the PR is still loading.
#[derive(Clone)]
pub struct MergeDialog {
    pub pr: PR,
    method: String,
    delete_branch: bool,
    /// `None` until the user decides; then auto-merge follows whether merging is blocked.
    auto: Option<bool>,
    admin: bool,
}

/// The repo's settings, narrowed by the base branch's rules, which GitHub enforces too.
fn allowed_methods(d: &PrDetail) -> Vec<Method> {
    METHODS
        .into_iter()
        .filter(|(id, _)| {
            let repo = match *id {
                "SQUASH" => d.repository.squash_merge_allowed,
                "MERGE" => d.repository.merge_commit_allowed,
                _ => d.repository.rebase_merge_allowed,
            };
            repo && branch_allows(d, id)
        })
        .collect()
}

fn branch_allows(d: &PrDetail, method: &str) -> bool {
    let Some(base) = &d.base_ref else { return true };
    let linear = base
        .branch_protection_rule
        .as_ref()
        .is_some_and(|r| r.requires_linear_history)
        || base
            .rules
            .nodes
            .iter()
            .any(|r| r.kind == "REQUIRED_LINEAR_HISTORY");
    if linear && method == "MERGE" {
        return false;
    }
    base.rules
        .nodes
        .iter()
        .filter(|r| r.kind == "PULL_REQUEST")
        .filter_map(|r| r.parameters.as_ref())
        .map(|p| &p.allowed_merge_methods)
        .all(|m| m.is_empty() || m.iter().any(|m| m == method))
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Ready {
    Yes,
    Caution,
    No,
}

/// Explains GitHub's merge-button state.
fn merge_state(d: &PrDetail) -> (Ready, &'static str) {
    match d.merge_state_status.as_str() {
        "CLEAN" => (
            Ready::Yes,
            "This branch has no conflicts and all requirements are met",
        ),
        "HAS_HOOKS" => (Ready::Yes, "Ready to merge (pre-receive hooks will run)"),
        "UNSTABLE" => (
            Ready::Caution,
            "Some checks are failing or pending, but merging is allowed",
        ),
        "BEHIND" => (
            Ready::Caution,
            "This branch is out of date with the base branch",
        ),
        "BLOCKED" => (
            Ready::No,
            "Merging is blocked: required reviews or checks aren't satisfied",
        ),
        "DIRTY" => (Ready::No, "This branch has conflicts that must be resolved"),
        "DRAFT" => (Ready::No, "This pull request is still a draft"),
        _ => (
            Ready::Caution,
            "Checking whether this branch can be merged…",
        ),
    }
}

impl MergeDialog {
    pub fn new(pr: PR) -> MergeDialog {
        MergeDialog {
            pr,
            method: String::new(),
            delete_branch: true,
            auto: None,
            admin: false,
        }
    }

    fn auto(&self, d: &PrDetail) -> bool {
        self.auto.unwrap_or(
            d.merge_state_status == "BLOCKED" && !d.viewer_can_merge_as_admin && !self.admin,
        )
    }

    /// The picked method, else the viewer's default, else the first allowed.
    fn selected(&self, d: &PrDetail) -> Option<Method> {
        let want = if self.method.is_empty() {
            &d.repository.viewer_default_merge_method
        } else {
            &self.method
        };
        let methods = allowed_methods(d);
        methods
            .iter()
            .find(|(id, _)| id == want)
            .or(methods.first())
            .copied()
    }

    /// Why merging would be refused, or `None` when it can go ahead.
    fn blocked(&self, d: &PrDetail) -> Option<String> {
        if d.state != "OPEN" {
            return Some(format!("This pull request is {}", d.state.to_lowercase()));
        }
        if d.is_draft {
            return Some("Draft: press W to mark it ready for review first".into());
        }
        if self.selected(d).is_none() {
            return Some("This repository doesn't allow any merge method you can use".into());
        }
        match d.merge_state_status.as_str() {
            "DIRTY" => Some("Resolve conflicts before merging".into()),
            "BLOCKED" if !self.auto(d) && !self.admin => Some(if d.viewer_can_merge_as_admin {
                "Blocked: enable auto-merge (a) or bypass as admin (!)".into()
            } else {
                "Blocked: enable auto-merge (a)".into()
            }),
            _ => None,
        }
    }
}

impl App {
    pub fn merge_detail(&self) -> Option<&PrDetail> {
        let key = self.merge.as_ref()?.pr.key();
        self.cache.get(&key)?.detail.as_deref()
    }

    pub fn open_merge(&mut self, pr: PR) {
        if self.merging.contains_key(&pr.key()) {
            self.status = format!("#{} is already merging", pr.number);
            return;
        }
        self.status.clear();
        self.load_pr(&pr);
        self.merge = Some(MergeDialog::new(pr));
        self.spin();
    }

    pub fn handle_merge_key(&mut self, key: Key) {
        if matches!(key.name.as_str(), "esc" | "q" | "n") {
            self.merge = None;
            return;
        }
        // Options wait for the PR, so a key can't pick something it doesn't allow.
        let Some(d) = self.merge_detail().cloned() else {
            return;
        };
        let Some(m) = &mut self.merge else { return };
        let methods = allowed_methods(&d);
        let at = m
            .selected(&d)
            .and_then(|s| methods.iter().position(|x| *x == s))
            .unwrap_or(0);
        match key.name.as_str() {
            "up" | "k" if !methods.is_empty() => {
                m.method = methods[at.saturating_sub(1)].0.into();
            }
            "down" | "j" if !methods.is_empty() => {
                m.method = methods[(at + 1).min(methods.len() - 1)].0.into();
            }
            "b" => m.delete_branch = !m.delete_branch,
            "a" => {
                m.auto = Some(!m.auto(&d));
                if m.auto(&d) {
                    m.admin = false;
                }
            }
            "!" if d.viewer_can_merge_as_admin => {
                m.admin = !m.admin;
                if m.admin {
                    m.auto = Some(false);
                }
            }
            "enter" | "y" => {
                if m.blocked(&d).is_some() {
                    return;
                }
                let m = m.clone();
                self.merge = None;
                self.run_merge(m, d);
            }
            _ => {}
        }
    }

    /// Merges in the background, so moving around never waits on GitHub.
    fn run_merge(&mut self, m: MergeDialog, d: PrDetail) {
        let Some((id, label)) = m.selected(&d) else {
            return;
        };
        let demo = self.demo;
        let auto = m.auto(&d);
        self.merging.insert(m.pr.key(), m.pr.number);
        self.task(move || {
            let result = if demo {
                demo::record(&m.pr, if auto { "auto" } else { "merged" });
                Ok(github::MergeOutcome {
                    delete_ref: None,
                    queued: false,
                })
            } else {
                text_err(github::merge_pr(
                    &m.pr,
                    &d,
                    id,
                    m.delete_branch,
                    auto,
                    m.admin,
                ))
            };
            let (outcome, result) = match result {
                Ok(o) => (o, Ok(())),
                Err(e) => (
                    github::MergeOutcome {
                        delete_ref: None,
                        queued: false,
                    },
                    Err(e),
                ),
            };
            let done = Done::Merged {
                method: label,
                auto,
                outcome,
            };
            Some(Msg::Done(m.pr, done, result))
        });
        self.spin();
    }

    pub fn merge_view(&self) -> Vec<String> {
        let Some(m) = &self.merge else {
            return Vec::new();
        };
        let th = theme();
        let width = self.width.saturating_sub(6).clamp(30, 64);
        let (text, muted) = (ui::text(), ui::muted());
        let d = self.merge_detail();
        let (color, icon) = match d.map(|d| merge_state(d).0) {
            None | Some(Ready::Yes) => (th.add_bar, "✓"),
            Some(Ready::Caution) => (th.thread_border, "●"),
            Some(Ready::No) => (th.del_bar, "✗"),
        };
        let mut body = vec![
            bold(color).render(&format!("Merge PR #{}?", m.pr.number)),
            String::new(),
            ui::text_bold().render(&ellipsis(&m.pr.title, width)),
            muted.render(&ellipsis(
                &format!("{} · {}", m.pr.slug(), m.pr.author_login()),
                width,
            )),
            String::new(),
        ];
        let err = self
            .open_err(&m.pr)
            .filter(|_| d.is_none())
            .map(|e| ui::red().render(&ellipsis(&format!("Error: {e}"), width)));
        let Some(d) = d else {
            body.push(err.unwrap_or_else(|| {
                ui::orange().render(&format!("{} Loading PR...", self.spinner_frame()))
            }));
            return ui::dialog(&body, color, width);
        };

        body.push(format!(
            "{}  {}",
            bold(color).render(icon),
            text.render(&ellipsis(merge_state(d).1, width - 3))
        ));
        if let Some(a) = &d.auto_merge_request {
            body.push(format!(
                "{}  {}",
                fg(th.add_bar).render("✓"),
                muted.render(&format!(
                    "Auto-merge is already enabled ({})",
                    a.merge_method.to_lowercase()
                ))
            ));
        }
        body.push(String::new());

        let selected = m.selected(d);
        for method in allowed_methods(d) {
            body.push(if Some(method) == selected {
                bold(th.add_bar).render("● ") + &ui::text_bold().render(method.1)
            } else {
                muted.render("○ ") + &text.render(method.1)
            });
        }
        body.push(String::new());

        let check = |on: bool| {
            if on {
                ui::green().render("[✓] ")
            } else {
                muted.render("[ ] ")
            }
        };
        let auto = m.auto(d);
        if !d.is_cross_repo {
            let room = width.saturating_sub(30).max(8);
            let branch = ui::chip(
                &ellipsis(&d.head_ref_name, room),
                th.branch_fg,
                th.branch_bg,
            );
            body.push(format!(
                "{}{}{branch}{}{}",
                check(m.delete_branch),
                text.render("Delete "),
                text.render(" after merge"),
                muted.render("  b")
            ));
        }
        body.push(format!(
            "{}{}{}",
            check(auto),
            text.render("Enable auto-merge"),
            muted.render("  a")
        ));
        if d.viewer_can_merge_as_admin && d.merge_state_status == "BLOCKED" {
            body.push(format!(
                "{}{}{}",
                check(m.admin),
                text.render("Bypass rules and merge as admin"),
                muted.render("  !")
            ));
        }
        body.push(String::new());
        body.push(match m.blocked(d) {
            Some(why) => ui::red().render(&ellipsis(&why, width)),
            None => ui::button_row(
                ui::button(
                    "y",
                    th.add_bar,
                    if auto { "Enable auto-merge" } else { "Merge" },
                ),
                "Cancel",
                "↑↓ method",
                width,
            ),
        });
        ui::dialog(&body, color, width)
    }

    /// The load error of the open view, if it shows `pr`.
    fn open_err(&self, pr: &PR) -> Option<&str> {
        let v = self.detail.as_ref().filter(|v| v.pr.same(pr))?;
        v.err.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn detail(extra: serde_json::Value) -> PrDetail {
        let mut d = json!({
            "state": "OPEN", "mergeStateStatus": "CLEAN",
            "repository": {"squashMergeAllowed": true, "mergeCommitAllowed": true,
                "rebaseMergeAllowed": true, "viewerDefaultMergeMethod": "MERGE"},
        });
        for (k, v) in extra.as_object().unwrap() {
            d[k] = v.clone();
        }
        serde_json::from_value(d).unwrap()
    }

    fn ids(d: &PrDetail) -> Vec<&str> {
        allowed_methods(d).iter().map(|m| m.0).collect()
    }

    #[test]
    fn branch_rules_narrow_the_methods() {
        assert_eq!(ids(&detail(json!({}))), ["SQUASH", "MERGE", "REBASE"]);
        let linear = detail(json!({"baseRef": {"rules": {"nodes": []},
            "branchProtectionRule": {"requiresLinearHistory": true}}}));
        assert_eq!(ids(&linear), ["SQUASH", "REBASE"]);
        let ruleset = detail(json!({"baseRef": {"rules": {"nodes": [
            {"type": "PULL_REQUEST", "parameters": {"allowedMergeMethods": ["REBASE"]}},
            {"type": "DELETION", "parameters": null}]}}}));
        assert_eq!(ids(&ruleset), ["REBASE"]);
        // The viewer's default isn't allowed there, so the first allowed one is picked.
        let m = MergeDialog::new(PR::default());
        assert_eq!(m.selected(&ruleset).unwrap().0, "REBASE");
        assert_eq!(m.selected(&detail(json!({}))).unwrap().0, "MERGE");
    }

    #[test]
    fn says_why_a_merge_is_blocked() {
        let mut m = MergeDialog::new(PR::default());
        let why = |m: &MergeDialog, d| m.blocked(&detail(d)).unwrap_or_default();
        assert_eq!(why(&m, json!({})), "");
        assert!(why(&m, json!({"state": "MERGED"})).contains("merged"));
        assert!(why(&m, json!({"isDraft": true})).contains("press W"));
        assert!(why(&m, json!({"mergeStateStatus": "DIRTY"})).contains("conflicts"));
        // Blocked with no way around it: auto-merge is on by default.
        assert_eq!(why(&m, json!({"mergeStateStatus": "BLOCKED"})), "");
        let admin = json!({"mergeStateStatus": "BLOCKED", "viewerCanMergeAsAdmin": true});
        assert!(why(&m, admin.clone()).contains("bypass as admin"));
        m.admin = true;
        assert_eq!(why(&m, admin), "");
    }
}
