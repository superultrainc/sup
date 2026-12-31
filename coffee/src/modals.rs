//! Everything that opens over the page: palette, merge, confirm, comment, pickers, feedback, setup, help.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use coffee::pasteboard::{Item, general};
use coffee::*;

use crate::agent_links;
use crate::app::{Act, Confirm, PrTab, SupApp, Write, reveal, theme};
use crate::conversation::latest_reviews;
use crate::fonts::FontTarget;
use crate::github::{self, RepoLabel, ReviewerCandidate};
use crate::model::{PR, PrDetail, get_requested_reviewer_names, login};
use crate::open_in::OpenIn;
use crate::piece::rows;
use crate::sort::SortColumn;
use crate::theme::{
    GlassPillStyle, THEMES, ThemeSpec, WINDOW_MATERIALS, current_material, current_theme,
    label_colors, set_theme_by_id,
};
use crate::url_handler::{self, BrowserExtensionTarget};
use crate::widgets::*;

pub const PICK_H: f32 = 34.0;
pub const CATEGORIES: [&str; 3] = ["Bug", "Feature", "Feedback"];

pub enum Modal {
    /// With the commands its query matches.
    Palette(Picker, Vec<Command>),
    Merge(MergeState),
    Confirm(Confirm, PR),
    Comment(CommentState),
    People(PeopleState),
    /// With the theme to go back to.
    Theme(Picker, &'static str),
    Font {
        p: Picker,
        target: FontTarget,
        options: Vec<String>,
        before: &'static str,
    },
    Feedback(FeedbackState),
    Extension(ExtensionState),
    Help(String),
}

#[derive(Default)]
pub struct Picker {
    pub query: String,
    pub cursor: usize,
}

// ---- Merging, as in the GPUI app ----

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MergeMethod {
    pub id: &'static str,
    pub label: &'static str,
}

const METHODS: [MergeMethod; 3] = [
    MergeMethod {
        id: "SQUASH",
        label: "Squash and merge",
    },
    MergeMethod {
        id: "MERGE",
        label: "Create a merge commit",
    },
    MergeMethod {
        id: "REBASE",
        label: "Rebase and merge",
    },
];

fn branch_allows(d: &PrDetail, id: &str) -> bool {
    let Some(b) = &d.base_ref else { return true };
    let linear = b
        .branch_protection_rule
        .as_ref()
        .is_some_and(|r| r.requires_linear_history);
    if id == "MERGE"
        && (linear
            || b.rules
                .nodes
                .iter()
                .any(|r| r.kind == "REQUIRED_LINEAR_HISTORY"))
    {
        return false;
    }
    b.rules
        .nodes
        .iter()
        .filter(|r| r.kind == "PULL_REQUEST")
        .filter_map(|r| r.parameters.as_ref())
        .all(|p| {
            p.allowed_merge_methods.is_empty() || p.allowed_merge_methods.iter().any(|m| m == id)
        })
}

pub fn allowed_merge_methods(d: &PrDetail) -> Vec<MergeMethod> {
    let r = &d.repository;
    let repo = [
        r.squash_merge_allowed,
        r.merge_commit_allowed,
        r.rebase_merge_allowed,
    ];
    METHODS
        .into_iter()
        .zip(repo)
        .filter(|(m, ok)| *ok && branch_allows(d, m.id))
        .map(|(m, _)| m)
        .collect()
}

fn merge_status(d: &PrDetail) -> (i8, &'static str) {
    match d.merge_state_status.as_str() {
        "CLEAN" => (
            1,
            "This branch has no conflicts and all requirements are met",
        ),
        "HAS_HOOKS" => (1, "Ready to merge (pre-receive hooks will run)"),
        "UNSTABLE" => (
            0,
            "Some checks are failing or pending, but merging is allowed",
        ),
        "BEHIND" => (0, "This branch is out of date with the base branch"),
        "BLOCKED" => (
            -1,
            "Merging is blocked: required reviews or checks aren't satisfied",
        ),
        "DIRTY" => (-1, "This branch has conflicts that must be resolved"),
        "DRAFT" => (-1, "This pull request is still a draft"),
        _ => (0, "Checking whether this branch can be merged…"),
    }
}

#[derive(Clone)]
pub struct MergeState {
    pub pr: PR,
    /// Empty for the repository's default.
    pub method: String,
    pub delete_branch: bool,
    pub auto: bool,
    pub admin: bool,
}

impl MergeState {
    pub fn new(pr: PR, d: Option<&PrDetail>) -> Self {
        let auto =
            d.is_some_and(|d| d.merge_state_status == "BLOCKED" && !d.viewer_can_merge_as_admin);
        Self {
            pr,
            method: String::new(),
            delete_branch: true,
            auto,
            admin: false,
        }
    }

    pub fn selected(&self, d: Option<&PrDetail>) -> Option<MergeMethod> {
        let d = d?;
        let all = allowed_merge_methods(d);
        let want = if self.method.is_empty() {
            &d.repository.viewer_default_merge_method
        } else {
            &self.method
        };
        all.iter().find(|m| m.id == want).or(all.first()).copied()
    }

    pub fn blocked(&self, d: Option<&PrDetail>) -> Option<String> {
        let Some(d) = d else {
            return Some("Loading pull request…".into());
        };
        if d.state != "OPEN" {
            return Some(format!("This pull request is {}", d.state.to_lowercase()));
        }
        if d.is_draft {
            return Some("Draft: press W to mark it ready for review first".into());
        }
        if self.selected(Some(d)).is_none() {
            return Some("This repository doesn't allow any merge method you can use".into());
        }
        match d.merge_state_status.as_str() {
            "DIRTY" => Some("Resolve conflicts before merging".into()),
            "BLOCKED" if !self.auto && !self.admin => {
                Some("Blocked: enable auto-merge (a) or bypass as admin (!)".into())
            }
            _ => None,
        }
    }
}

// ---- Comments and @-mentions ----

pub struct CommentState {
    pub kind: Write,
    pub pr: PR,
    pub body: String,
    pub people: Vec<ReviewerCandidate>,
    pub matches: Vec<ReviewerCandidate>,
    pub caret: usize,
}

thread_local! {
    /// Who Tab or Return would complete to: `edit_command` takes a bare function.
    static MENTION: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn is_login(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'/' | b'_')
}

/// Where the `@name` being typed before `caret` starts, past the `@`.
fn mention_start(text: &str, caret: usize) -> Option<usize> {
    let b = &text.as_bytes()[..caret.min(text.len())];
    let start = b.iter().rposition(|c| !is_login(*c)).map_or(0, |i| i + 1);
    if start == 0 || b[start - 1] != b'@' {
        return None;
    }
    let ok = start < 2 || b[start - 2].is_ascii_whitespace() || b"([{\"'".contains(&b[start - 2]);
    ok.then_some(start)
}

fn complete(text: &str, sel: std::ops::Range<usize>, command: &str) -> Option<TextEdit> {
    if !matches!(command, "insertTab:" | "insertNewline:") {
        return None;
    }
    let id = MENTION.with(|m| m.borrow_mut().take())?;
    let start = mention_start(text, sel.start)?;
    let replacement = format!("{id} ");
    let at = start + replacement.len();
    Some(TextEdit {
        range: start..sel.end,
        replacement,
        selection: at..at,
    })
}

/// Where an edit from `old` to `new` left the caret.
fn caret_after(old: &str, new: &str) -> usize {
    let same = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut at = new.len() - same;
    while !new.is_char_boundary(at) {
        at += 1;
    }
    at
}

impl CommentState {
    /// People on the PR first, then everyone else who can be mentioned.
    pub fn set_people(&mut self, cands: Vec<ReviewerCandidate>, d: Option<&PrDetail>, user: &str) {
        let mut ids = vec![self.pr.author_login().to_string()];
        if let Some(d) = d {
            ids.extend(
                d.comments
                    .nodes
                    .iter()
                    .map(|c| login(&c.author).to_string()),
            );
            ids.extend(d.reviews.nodes.iter().map(|r| login(&r.author).to_string()));
            let threads = d
                .review_threads
                .nodes
                .iter()
                .flat_map(|t| &t.comments.nodes);
            ids.extend(threads.map(|c| login(&c.author).to_string()));
        }
        let names: HashMap<&str, &str> = cands
            .iter()
            .map(|c| (c.id.as_str(), c.name.as_str()))
            .collect();
        let here = ids.into_iter().map(|id| ReviewerCandidate {
            name: names.get(id.as_str()).unwrap_or(&"").to_string(),
            team: false,
            suggested: false,
            id,
        });
        let mut seen: HashSet<String> = [user.to_string(), String::new()].into();
        let here: Vec<_> = here.collect();
        self.people = here
            .into_iter()
            .chain(cands)
            .filter(|c| seen.insert(c.id.clone()))
            .collect();
        self.rematch();
    }

    fn typed(&mut self, text: &str) {
        self.caret = caret_after(&self.body, text);
        self.body = text.to_string();
        self.rematch();
    }

    fn rematch(&mut self) {
        self.matches.clear();
        if let Some(start) = mention_start(&self.body, self.caret) {
            let q = self.body[start..self.caret].to_lowercase();
            let first = |c: &&ReviewerCandidate| c.id.to_lowercase().starts_with(&q);
            let rest = |c: &&ReviewerCandidate| {
                !first(c)
                    && (c.id.to_lowercase().contains(&q) || c.name.to_lowercase().contains(&q))
            };
            let all = self
                .people
                .iter()
                .filter(first)
                .chain(self.people.iter().filter(rest));
            self.matches = all.take(5).cloned().collect();
        }
        let top = self.matches.first().map(|c| c.id.clone());
        MENTION.with(|m| *m.borrow_mut() = top);
    }
}

// ---- Reviewers and labels ----

pub struct PeopleState {
    pub labels: bool,
    pub pr: PR,
    pub loading: bool,
    pub err: Option<String>,
    pub options: Vec<ReviewerCandidate>,
    pub query: String,
    pub cursor: usize,
    pub selected: HashSet<String>,
    pub initial: HashSet<String>,
    /// Label colours by name.
    pub colors: HashMap<String, String>,
}

impl PeopleState {
    fn new(labels: bool, pr: PR, initial: HashSet<String>) -> Self {
        Self {
            labels,
            pr,
            loading: true,
            err: None,
            options: Vec::new(),
            query: String::new(),
            cursor: 0,
            selected: initial.clone(),
            initial,
            colors: HashMap::new(),
        }
    }

    pub fn reviewers(pr: PR, d: Option<&PrDetail>, cached: Vec<ReviewerCandidate>) -> Self {
        let owner = &pr.repository.owner.login;
        let initial = match d {
            Some(d) => {
                let asked = d
                    .review_requests
                    .nodes
                    .iter()
                    .filter_map(|n| n.requested_reviewer.as_ref());
                let id = |r: &crate::model::RequestedReviewer| match (
                    r.login.is_empty(),
                    r.slug.is_empty(),
                ) {
                    (false, _) => Some(r.login.clone()),
                    (_, false) => Some(format!("{owner}/{}", r.slug)),
                    _ => None,
                };
                asked.filter_map(id).collect()
            }
            None => get_requested_reviewer_names(&pr)
                .split_whitespace()
                .map(str::to_string)
                .collect(),
        };
        let mut s = Self::new(false, pr, initial);
        if !cached.is_empty() {
            s.set_options(cached, d);
        }
        s
    }

    pub fn labels(pr: PR, d: &PrDetail) -> Self {
        let on = &d.labels.nodes;
        let mut s = Self::new(true, pr, on.iter().map(|l| l.name.clone()).collect());
        s.colors = on
            .iter()
            .map(|l| (l.name.clone(), l.color.clone()))
            .collect();
        s
    }

    pub fn set_labels(&mut self, labels: Vec<RepoLabel>) {
        let mut out = Vec::new();
        for l in labels {
            self.colors.insert(l.name.clone(), l.color);
            out.push(ReviewerCandidate {
                id: l.name,
                name: l.description,
                team: false,
                suggested: false,
            });
        }
        self.set_options(out, None);
        self.loading = false;
    }

    pub fn set_options(&mut self, cands: Vec<ReviewerCandidate>, d: Option<&PrDetail>) {
        let author = if self.labels {
            ""
        } else {
            self.pr.author_login()
        };
        let reviewed: HashSet<String> = d
            .map(latest_reviews)
            .unwrap_or_default()
            .into_iter()
            .map(|(who, _)| who)
            .collect();
        let mut seen: HashSet<String> = [author.to_string()].into();
        let asked = self.initial.iter().map(|id| ReviewerCandidate {
            id: id.clone(),
            name: String::new(),
            team: !self.labels && id.contains('/'),
            suggested: false,
        });
        let mut all: Vec<_> = cands
            .into_iter()
            .chain(asked)
            .filter(|c| seen.insert(c.id.clone()))
            .collect();
        all.sort_by_cached_key(|c| {
            let rank = match c {
                c if self.initial.contains(&c.id) => 0,
                c if c.suggested => 1,
                c if reviewed.contains(&c.id) => 2,
                c if !c.team => 3,
                _ => 4,
            };
            (rank, c.id.to_lowercase())
        });
        self.options = all;
        self.cursor = self.cursor.min(self.visible().len().saturating_sub(1));
    }

    pub fn visible(&self) -> Vec<&ReviewerCandidate> {
        let q = self.query.trim().to_lowercase();
        let has = |c: &&ReviewerCandidate| {
            c.id.to_lowercase().contains(&q) || c.name.to_lowercase().contains(&q)
        };
        self.options.iter().filter(has).collect()
    }

    /// What saving would add and remove.
    pub fn changes(&self) -> (Vec<String>, Vec<String>) {
        let minus = |a: &HashSet<String>, b: &HashSet<String>| {
            let mut out: Vec<String> = a.difference(b).cloned().collect();
            out.sort();
            out
        };
        (
            minus(&self.selected, &self.initial),
            minus(&self.initial, &self.selected),
        )
    }

    fn toggle(&mut self, i: usize) {
        self.cursor = i;
        if let Some(id) = self.visible().get(i).map(|c| c.id.clone())
            && !self.selected.remove(&id)
        {
            self.selected.insert(id);
        }
    }
}

// ---- Feedback and browser setup ----

pub struct FeedbackState {
    pub category: usize,
    pub title: String,
    pub details: String,
    pub sending: bool,
    pub err: Option<String>,
}

impl Default for FeedbackState {
    fn default() -> Self {
        Self {
            category: 2,
            title: String::new(),
            details: String::new(),
            sending: false,
            err: None,
        }
    }
}

pub struct ExtensionState {
    pub path: Option<PathBuf>,
    browser: BrowserExtensionTarget,
    copied_url: bool,
    copied_path: bool,
    /// Claude Code's global instructions, and whether they already hold the PR-link rule.
    claude: Option<(PathBuf, bool)>,
    err: Option<String>,
}

impl ExtensionState {
    pub fn open() -> Self {
        let (path, err) = match url_handler::install_bundled_extension() {
            Ok(p) => (Some(p), None),
            Err(e) => (None, Some(e)),
        };
        let claude = std::env::var_os("HOME").and_then(|h| agent_links::claude_file(Path::new(&h)));
        Self {
            path,
            browser: url_handler::detect_extension_browser(),
            copied_url: false,
            copied_path: false,
            claude: claude.map(|p| (p.clone(), agent_links::is_enabled(&p))),
            err,
        }
    }

    pub fn toggle_claude(&mut self) {
        if let Some((path, on)) = &mut self.claude {
            match agent_links::set_enabled(path, !*on) {
                Ok(()) => *on = !*on,
                Err(e) => self.err = Some(format!("Could not update {}: {e}", path.display())),
            }
        }
    }
}

// ---- The palette's commands ----

pub struct Command {
    section: &'static str,
    label: String,
    key: &'static str,
    act: Act,
}

pub fn commands(app: &SupApp, query: &str) -> Vec<Command> {
    let q = query.trim().to_lowercase();
    let pr = app.current_pr();
    let open = app.open();
    let mut out: Vec<Command> = Vec::new();
    let mut section = "Actions";
    macro_rules! add {
        ($label:expr, $key:expr, $act:expr) => {
            out.push(Command {
                section,
                label: $label.into(),
                key: $key,
                act: $act,
            })
        };
    }
    if let Some(pr) = &pr {
        if open.is_none() {
            add!("Open pull request", "↩", Act::OpenPr(PrTab::Conversation));
            add!("Open diff (Files changed)", "D", Act::OpenPr(PrTab::Files));
        }
        add!("Checkout PR locally", "", Act::Checkout);
        add!("Merge pull request", "M", Act::Merge);
        add!("Approve pull request", "⇧A", Act::Ask(Confirm::Approve));
        if open
            .and_then(|v| v.detail.as_ref())
            .is_some_and(|d| !d.runs_awaiting_approval().is_empty())
        {
            add!("Approve workflows to run", "", Act::ApproveRuns);
        }
        add!("Request changes", "⇧D", Act::Write(Write::RequestChanges));
        add!("Comment on pull request", "⇧M", Act::Write(Write::Comment));
        if open.is_some() {
            add!("Edit reviewers", "R", Act::EditReviewers);
            add!("Edit labels", "L", Act::EditLabels);
            add!("View images full size", "I", Act::Gallery);
        }
        add!(
            if pr.is_draft {
                "Mark ready for review"
            } else {
                "Convert to draft"
            },
            "⇧W",
            Act::ToggleDraft
        );
        add!("Close pull request", "⇧X", Act::Ask(Confirm::Close));
        add!("Open in browser", "O", Act::Browser);
        let last = OpenIn::preferred();
        for &to in OpenIn::installed() {
            add!(
                format!("Open in {}", to.name()),
                if Some(to) == last { "E" } else { "" },
                Act::OpenIn(Some(to))
            );
        }
        add!("Copy PR link", "C", Act::CopyLink);
    }
    if open.is_some() {
        section = "View";
        for (tab, key) in PrTab::ALL.into_iter().zip(["1", "2", "3", "4"]) {
            add!(format!("Switch to {} tab", tab.label()), key, Act::Tab(tab));
        }
        add!(
            "Cycle diff layout (auto / split / unified)",
            "s",
            Act::CycleLayout
        );
        add!("Toggle line wrap", "w", Act::ToggleWrap);
    } else {
        add!("Open all filtered PRs in browser", "⇧O", Act::BrowserAll);
        section = "Filter";
        add!("Toggle preview pane", "Space", Act::TogglePreview);
        add!("My pull requests", "a", Act::ToggleMyPrs);
        add!("My review requests", "r", Act::ToggleMyReviews);
        add!("Cycle status filter", "s", Act::CycleStatus(1));
        add!("Cycle repository filter", "p", Act::CycleRepo(1));
        if app.filter.is_active() {
            add!("Clear all filters", "Esc", Act::ClearFilters);
        }
    }
    section = "Appearance";
    add!(
        format!("Switch theme… ({})", current_theme().name),
        "t",
        Act::Themes
    );
    add!(
        format!("Change code font… ({})", FontTarget::Code.name()),
        "",
        Act::Fonts(FontTarget::Code)
    );
    add!(
        format!("Change interface font… ({})", FontTarget::Ui.name()),
        "",
        Act::Fonts(FontTarget::Ui)
    );
    for m in WINDOW_MATERIALS {
        add!(format!("Material: {}", m.name), "", Act::SetMaterial(m.id));
    }
    if !q.is_empty() {
        for s in THEMES {
            section = if s.is_dark {
                "Themes · Dark"
            } else {
                "Themes · Light"
            };
            add!(format!("Theme: {}", s.name), "", Act::SetTheme(s.id));
        }
    }
    if url_handler::is_sup_default_browser() {
        section = "GitHub Links";
        let name = url_handler::fallback_browser_name();
        add!(
            format!("Restore {name} as default browser"),
            "",
            Act::RestoreBrowser
        );
    }
    section = "Sup";
    add!("Check for Updates…", "", Act::Releases);
    add!(
        "Open GitHub PR links in Sup (browser extension, Claude Code)…",
        "",
        Act::Extension
    );
    add!(
        "Send feedback (create issue in superultrainc/sup)…",
        "",
        Act::Feedback
    );
    let star = if app.starred {
        "Starred superultrainc/sup ★"
    } else {
        "Star superultrainc/sup on GitHub ★"
    };
    add!(star, "", Act::Star);
    if github::has_oauth_token() {
        section = "Account";
        add!("Sign out of GitHub", "", Act::SignOut);
    }
    section = "General";
    add!("Refresh", "R", Act::Refresh);
    add!("Keyboard shortcuts", "?", Act::Help);
    add!("Quit sup", "⌘Q", Act::Quit);

    let main = out.len();
    if open.is_none() {
        section = "Repositories";
        for (i, r) in app.filter.repos.iter().enumerate() {
            add!(r.clone(), "", Act::JumpRepo(Some(i)));
        }
        if app.filter.repo_filter_index.is_some() {
            add!("All repositories", "", Act::JumpRepo(None));
        }
    }
    let repos = out.split_off(main);
    if open.is_none() {
        section = "Sort";
        for c in SortColumn::ALL {
            let reverse = if app.sort.by == c { " (reverse)" } else { "" };
            add!(format!("Sort by {}{reverse}", c.name()), "", Act::SortBy(c));
        }
    }
    // Typing is most often for a repository, so those come first then.
    if q.is_empty() {
        out.extend(repos);
    } else {
        out.splice(0..0, repos);
    }
    out.retain(|c| {
        format!("{} {}", c.label, c.section)
            .to_lowercase()
            .contains(&q)
    });
    out
}

fn themes(q: &str) -> Vec<&'static ThemeSpec> {
    let q = q.trim().to_lowercase();
    let kind = |s: &ThemeSpec| if s.is_dark { "dark" } else { "light" };
    THEMES
        .iter()
        .filter(|s| {
            format!("{} {} {}", s.name, s.id, kind(s))
                .to_lowercase()
                .contains(&q)
        })
        .collect()
}

fn fonts<'a>(options: &'a [String], q: &str) -> Vec<&'a String> {
    let q = q.trim().to_lowercase();
    options
        .iter()
        .filter(|o| o.to_lowercase().contains(&q))
        .collect()
}

const HELP: &[(&str, &[(&str, &str, &str)])] = &[
    (
        "Navigation",
        &[
            ("Move Down", "j / ↓", "down next arrow"),
            ("Move Up", "k / ↑", "up prev arrow"),
            ("Jump to Top", "g", "first top"),
            ("Jump to Bottom", "G", "last end bottom"),
            ("Open Pull Request", "↩ / v", "enter open view detail"),
            ("Open Diff", "d", "files changed patch"),
            ("Toggle Split Preview", "Space", "preview pane drawer"),
        ],
    ),
    (
        "Actions",
        &[
            ("Command Palette", "⌘K", "cmd+k commands palette"),
            ("Merge Pull Request", "m", "squash rebase merge"),
            ("Approve Pull Request", "A", "approve lgtm review"),
            ("Comment on Pull Request", "M", "comment review"),
            ("Edit Labels in a Pull Request", "l", "tag label add remove"),
            ("Open in Browser", "o", "github web url"),
            ("Open in Terminal or Agent", "e", "rex herdr t3 code claude"),
            ("Open All in Browser", "O", "github web all"),
            ("Copy Pull Request Link", "c", "clipboard copy url"),
            ("Refresh List", "R / ⌘R", "cmd+r reload sync"),
        ],
    ),
    (
        "Filter & Sort",
        &[
            (
                "Search Pull Requests",
                "/",
                "filter search find #repo @reviewer",
            ),
            (
                "Cycle Status Filter",
                "s / S",
                "status approved draft review",
            ),
            ("Cycle Repository Filter", "p / P", "repo project"),
            ("My Pull Requests", "a", "mine author"),
            ("Review Requests", "r", "reviews assigned"),
            ("Clear Filters / Back", "Esc", "escape reset clear"),
        ],
    ),
    (
        "App & Appearance",
        &[
            ("Switch Theme", "t", "theme dark light color"),
            ("Shortcuts", "?", "help keys keyboard"),
            ("Hide Sup", "⌘H", "cmd+h hide"),
            ("Hide Others", "⌥⌘H", "alt+cmd+h hide others"),
            ("Quit Sup", "⌘Q", "cmd+q quit exit"),
        ],
    ),
];

// ---- What the keys and buttons do ----

impl SupApp {
    pub fn show(&mut self, m: Modal, cx: &mut Cx) {
        cx.blur();
        let focus = match &m {
            Modal::Palette(..) | Modal::People(_) | Modal::Font { .. } | Modal::Help(_) => {
                Some("pick-input")
            }
            Modal::Comment(_) => Some("comment"),
            Modal::Feedback(_) => Some("fb-title"),
            _ => None,
        };
        self.modal = Some(m);
        if let Some(key) = focus {
            cx.focus(key);
        }
    }

    pub fn close_modal(&mut self, cx: &mut Cx) {
        match self.modal.take() {
            Some(Modal::Comment(c)) => {
                let key = crate::actions::draft_key(c.kind, &c.pr);
                if c.body.trim().is_empty() {
                    self.drafts.remove(&key);
                } else {
                    self.drafts.insert(key, c.body);
                }
            }
            Some(Modal::Feedback(f)) => {
                let blank = f.title.trim().is_empty() && f.details.trim().is_empty();
                self.feedback_draft = (!blank).then_some(f);
            }
            Some(Modal::Theme(_, before)) if before != current_theme().id => {
                set_theme_by_id(before);
                self.recolor(cx);
            }
            Some(Modal::Font { target, before, .. }) => target.set(before, false),
            _ => {}
        }
        cx.blur();
    }

    pub fn modal_detail(&self) -> Option<Arc<PrDetail>> {
        let pr = match self.modal.as_ref()? {
            Modal::Merge(m) => &m.pr,
            Modal::People(s) => &s.pr,
            _ => return None,
        };
        self.details.get(&pr.key()).cloned()
    }

    pub fn merge_state(&mut self, f: impl FnOnce(&mut MergeState)) {
        if let Some(Modal::Merge(m)) = &mut self.modal {
            f(m);
        }
    }

    /// Return in the dialog that is open, or its main button.
    pub fn submit(&mut self, cx: &mut Cx) {
        match &self.modal {
            Some(Modal::Palette(p, _)) => self.pick(p.cursor, cx),
            Some(Modal::Merge(_)) => self.confirm_merge(cx),
            Some(Modal::Confirm(what, pr)) => self.confirmed(*what, pr.clone(), cx),
            Some(Modal::Comment(_)) => self.send_comment(cx),
            Some(Modal::People(_)) => self.save_people(cx),
            Some(Modal::Theme(p, _)) => {
                let id = themes(&p.query)
                    .get(p.cursor)
                    .map_or(current_theme().id, |s| s.id);
                self.modal = None;
                cx.blur();
                self.set_theme(id, cx);
            }
            Some(Modal::Font {
                p, target, options, ..
            }) => {
                let target = *target;
                let name = fonts(options, &p.query)
                    .get(p.cursor)
                    .map_or(target.name().to_string(), |s| s.to_string());
                target.set(&name, true);
                self.modal = None;
                cx.blur();
                let what = if target == FontTarget::Code {
                    "Code font"
                } else {
                    "Interface font"
                };
                self.say(format!("{what}: {}", target.name()));
            }
            Some(Modal::Feedback(_)) => self.send_feedback(cx),
            Some(Modal::Extension(_)) | Some(Modal::Help(_)) => self.close_modal(cx),
            None => {}
        }
    }

    /// A click on row `i` of the list that is open.
    pub fn pick(&mut self, i: usize, cx: &mut Cx) {
        match &mut self.modal {
            Some(Modal::Palette(_, all)) => {
                let act = all.get(i).map(|c| c.act.clone());
                self.modal = None;
                cx.blur();
                if let Some(act) = act {
                    self.run(act, cx);
                }
            }
            Some(Modal::People(s)) => s.toggle(i),
            Some(Modal::Theme(..) | Modal::Font { .. }) => {
                self.move_to(i, cx);
                self.submit(cx);
            }
            Some(Modal::Merge(m)) => {
                let d = self.details.get(&m.pr.key());
                if let Some(x) = d
                    .map(|d| allowed_merge_methods(d))
                    .and_then(|a| a.get(i).copied())
                {
                    m.method = x.id.to_string();
                }
            }
            _ => {}
        }
    }

    fn pick_len(&self) -> (usize, usize) {
        match &self.modal {
            Some(Modal::Palette(p, all)) => (p.cursor, all.len()),
            Some(Modal::People(s)) => (s.cursor, s.visible().len()),
            Some(Modal::Theme(p, _)) => (p.cursor, themes(&p.query).len()),
            Some(Modal::Font { p, options, .. }) => (p.cursor, fonts(options, &p.query).len()),
            _ => (0, 0),
        }
    }

    fn move_by(&mut self, by: isize, cx: &mut Cx) {
        let (at, len) = self.pick_len();
        if len > 0 {
            self.move_to((at as isize + by).clamp(0, len as isize - 1) as usize, cx);
        }
    }

    /// Puts the cursor on row `i`, and shows the theme or font there.
    fn move_to(&mut self, i: usize, cx: &mut Cx) {
        let mut y = i as f32 * PICK_H;
        match &mut self.modal {
            Some(Modal::Palette(p, all)) => {
                p.cursor = i;
                y = palette_rows(all)
                    .iter()
                    .take_while(|(at, _)| *at < i)
                    .map(|(_, h)| h)
                    .sum();
                if i == 0 {
                    y = 0.0;
                }
            }
            Some(Modal::People(s)) => s.cursor = i,
            Some(Modal::Theme(p, _)) => {
                p.cursor = i;
                if let Some(s) = themes(&p.query).get(i) {
                    set_theme_by_id(s.id);
                    self.recolor(cx);
                }
            }
            Some(Modal::Font {
                p, target, options, ..
            }) => {
                p.cursor = i;
                if let Some(f) = fonts(options, &p.query).get(i) {
                    target.set(f, false);
                }
            }
            _ => return,
        }
        reveal(cx, "pick", y, PICK_H + HEAD_H);
    }

    fn typed_in_picker(&mut self, text: &str, cx: &mut Cx) {
        if matches!(self.modal, Some(Modal::Palette(..))) {
            let (query, cursor) = (text.to_string(), 0);
            let all = commands(self, text);
            self.modal = Some(Modal::Palette(Picker { query, cursor }, all));
        }
        match &mut self.modal {
            Some(Modal::Theme(p, _) | Modal::Font { p, .. }) => {
                (p.query, p.cursor) = (text.to_string(), 0);
            }
            Some(Modal::People(s)) => (s.query, s.cursor) = (text.to_string(), 0),
            Some(Modal::Help(q)) => *q = text.to_string(),
            _ => {}
        }
        cx.scroll_to("pick", pt(0.0, 0.0), false);
    }

    /// Puts the clicked name in the comment; Tab and Return do it inside the editor.
    pub fn accept_mention(&mut self, id: &str, cx: &mut Cx) {
        if let Some(Modal::Comment(c)) = &mut self.modal
            && let Some(start) = mention_start(&c.body, c.caret)
        {
            c.body.replace_range(start..c.caret, &format!("{id} "));
            c.caret = start + id.len() + 1;
            c.rematch();
            cx.focus_range("comment", c.caret..c.caret);
        }
    }

    pub fn extension(&mut self, what: &str) {
        let first = self.prs.first().filter(|_| !self.demo).map(PR::url);
        let Some(Modal::Extension(x)) = &mut self.modal else {
            return;
        };
        match what {
            "url" => {
                general().set(&[Item::Text(x.browser.extensions_url)]);
                if !x.browser.is_safari {
                    url_handler::open_browser_app(&x.browser.bundle_id);
                }
                x.copied_url = true;
                let said = format!("Copied {} — paste in address bar", x.browser.extensions_url);
                self.say(said);
            }
            "path" => {
                if let Some(p) = &x.path {
                    general().set(&[Item::Text(&p.to_string_lossy())]);
                    x.copied_path = true;
                }
            }
            "store" => {
                if let Some(url) = x.browser.store_url() {
                    url_handler::open_url_in_app(&x.browser.bundle_id, &url);
                }
            }
            _ => {
                let url = first.unwrap_or_else(|| format!("{}/pull/55", github::SUP_REPO_URL));
                url_handler::open_url_in_app(&x.browser.bundle_id, &url);
            }
        }
    }

    /// Keys while a dialog is open. Text fields have already taken what they type.
    pub fn modal_key(&mut self, e: &Event, cx: &mut Cx) {
        let typing = cx.is_focused("pick-input");
        let step = match (e.key, e.mods.ctrl) {
            ("up", _) | ("p" | "k", true) => -1,
            ("down", _) | ("n" | "j", true) => 1,
            _ => 0,
        };
        let (key, text) = (e.key, e.text);
        match &mut self.modal {
            Some(Modal::Comment(c)) if key == "escape" && !c.matches.is_empty() => {
                c.matches.clear();
                MENTION.with(|m| *m.borrow_mut() = None);
            }
            Some(Modal::Theme(..)) if typing && key == "escape" => cx.blur(),
            _ if key == "escape" => self.close_modal(cx),
            Some(Modal::Merge(m)) => {
                let d = self.details.get(&m.pr.key()).cloned();
                let step = if step != 0 {
                    step
                } else {
                    [("k", -1), ("j", 1)]
                        .iter()
                        .find(|k| k.0 == text)
                        .map_or(0, |k| k.1)
                };
                let act = match (key, text) {
                    _ if step != 0 => {
                        let all = d.as_deref().map(allowed_merge_methods).unwrap_or_default();
                        let now = m.selected(d.as_deref());
                        let at = all.iter().position(|x| Some(*x) == now).unwrap_or(0) as isize;
                        if !all.is_empty() {
                            m.method = all[(at + step).clamp(0, all.len() as isize - 1) as usize]
                                .id
                                .to_string();
                        }
                        return;
                    }
                    ("enter", _) | (_, "y") => Act::Submit,
                    (_, "q" | "n") => Act::CloseModal,
                    (_, "b") => Act::ToggleBranchDelete,
                    (_, "a") => Act::ToggleAuto,
                    (_, "!") => Act::ToggleAdmin,
                    _ => return,
                };
                self.run(act, cx);
            }
            Some(Modal::Confirm(..)) => match (key, text) {
                ("enter", _) | (_, "y" | "Y") => self.submit(cx),
                (_, "n" | "N" | "q") => self.close_modal(cx),
                _ => {}
            },
            Some(Modal::Feedback(_)) => match key {
                "tab" if cx.is_focused("fb-title") => cx.focus("fb-details"),
                "tab" => cx.focus("fb-title"),
                "enter" => self.submit(cx),
                _ => {}
            },
            Some(Modal::Help(_)) if !typing && matches!(text, "?" | "q") => self.close_modal(cx),
            Some(Modal::Extension(_)) if key == "enter" => self.close_modal(cx),
            Some(Modal::Palette(..)) if e.mods.ctrl && key == "k" => self.close_modal(cx),
            Some(Modal::Palette(..) | Modal::People(_) | Modal::Theme(..) | Modal::Font { .. })
                if step != 0 =>
            {
                self.move_by(step, cx);
            }
            Some(Modal::People(s)) if key == "tab" => s.toggle(s.cursor),
            Some(Modal::Theme(..)) if !typing && key != "enter" => match text {
                "j" => self.move_by(1, cx),
                "k" => self.move_by(-1, cx),
                "g" => self.move_to(0, cx),
                "G" => self.move_by(isize::MAX / 2, cx),
                "/" => cx.focus("pick-input"),
                _ => {}
            },
            Some(Modal::Palette(..) | Modal::People(_) | Modal::Theme(..) | Modal::Font { .. })
                if key == "enter" =>
            {
                self.submit(cx);
            }
            _ => {}
        }
    }
}

// ---- Drawing ----

pub fn render(app: &SupApp, win: Size) -> Option<Node> {
    let t = theme();
    let modal = app.modal.as_ref()?;
    let (body, top) = match modal {
        Modal::Palette(p, all) => (palette(p, all, win), Some(88.0)),
        Modal::Merge(m) => (merge(app, m), None),
        Modal::Confirm(what, pr) => (confirm(*what, pr), None),
        Modal::Comment(c) => (comment(c), None),
        Modal::People(s) => (people(app, s), None),
        Modal::Theme(p, _) => (theme_picker(p, win), Some(84.0)),
        Modal::Font {
            p, target, options, ..
        } => (font_picker(p, *target, options, win), Some(84.0)),
        Modal::Feedback(f) => (feedback(app, f), None),
        Modal::Extension(x) => (extension(x), None),
        Modal::Help(q) => (help(q, win), None),
    };
    let over = col()
        .key("modal")
        .absolute()
        .inset(0.0)
        .opaque()
        .bg(t.modal_backdrop())
        .items_center()
        .on_wheel(|_: &mut SupApp, _, _| {})
        .on_click(|this: &mut SupApp, _, cx| this.close_modal(cx));
    let card = shade(body, &t.modal_shadow())
        .key("card")
        .opaque()
        .rounded(22)
        .bg(t.modal_surface)
        .border(1.0, t.border_strong)
        .on_click(|_: &mut SupApp, _, _| {});
    Some(match top {
        Some(y) => over.pt(y).child(card),
        None => over.justify_center().child(card),
    })
}

fn title(s: &str) -> Node {
    text(s).size(15.5).weight(600).color(theme().text_bright)
}

fn small(s: impl Into<String>, c: Color) -> Node {
    text(s.into()).size(12).color(c)
}

fn button(label: &str, style: Option<GlassPillStyle>, act: Act) -> Node {
    let t = theme();
    let style = style.unwrap_or(GlassPillStyle {
        fill: t.control_bg().into(),
        hover_fill: t.surface_hover.into(),
        border: t.border,
        fg: t.text_secondary,
        shadow: t.pill_shadow(),
    });
    pill_sized(&style, label, act)
}

fn pill_sized(s: &GlassPillStyle, label: &str, act: Act) -> Node {
    let hover = s.hover_fill.clone();
    let n = row()
        .h(30)
        .px(16)
        .rounded(15)
        .items_center()
        .justify_center()
        .border(1.0, s.border);
    let n = shade(fill(n, &s.fill), &s.shadow).child(text(label).size(12).color(s.fg).lines(1));
    click(n, act).hover(move |n| fill(n, &hover))
}

fn foot(left: Node, right: Node) -> Node {
    row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(12)
        .child(left)
        .child(right)
}

fn field(value: &str, hold: &str) -> Node {
    let t = theme();
    input(value)
        .key("pick-input")
        .grow()
        .min_w(0)
        .size(14)
        .color(t.text_bright)
        .caret_color(t.accent)
        .placeholder(hold)
        .on_change(|this: &mut SupApp, e, cx| this.typed_in_picker(e.text, cx))
}

fn check(on: bool) -> Node {
    let t = theme();
    row()
        .w(15)
        .h(15)
        .shrink(0.0)
        .rounded(3)
        .items_center()
        .justify_center()
        .bg(if on { t.add_bg } else { t.bg })
        .border(1.0, if on { t.green } else { t.border_strong })
        .when(on, |n| {
            n.child(
                symbol("checkmark")
                    .size(8)
                    .weight(700)
                    .color(t.green_bright),
            )
        })
}

const HEAD_H: f32 = 25.0;

/// The palette's rows: which command each is, and its height with the heading above it.
fn palette_rows(all: &[Command]) -> Vec<(usize, f32)> {
    let mut last = "";
    let height = |(i, c): (usize, &Command)| {
        let head = c.section != last;
        last = c.section;
        (i, if head { PICK_H + HEAD_H } else { PICK_H })
    };
    all.iter().enumerate().map(height).collect()
}

fn pick_row(on: bool, i: usize) -> Node {
    let t = theme();
    let n = row()
        .h(PICK_H)
        .mx(10)
        .px(12)
        .rounded(12)
        .items_center()
        .justify_between()
        .gap(12);
    let n = if on {
        fill(n, &t.row_selected_fill())
    } else {
        n.hover(move |n| n.bg(t.row_hover_bg()))
    };
    click(n, Act::Pick(i))
}

fn nothing(s: String, h: f32) -> Node {
    row()
        .w_full()
        .h(h)
        .pt(24)
        .justify_center()
        .child(text(s).size(14).color(theme().muted))
}

fn palette(p: &Picker, all: &[Command], win: Size) -> Node {
    let t = theme();
    let h = 424.0f32.min(win.h - 204.0).max(120.0);
    let count = format!("{} commands", all.len());
    let list = if all.is_empty() {
        nothing(format!("No commands match \"{}\"", p.query), h)
    } else {
        let heights: Vec<f32> = palette_rows(all).iter().map(|r| r.1).collect();
        let cursor = p.cursor;
        rows(
            "pick",
            all.len(),
            578.0,
            move |_, i| heights[i],
            move |app, i| {
                let Some(Modal::Palette(_, all)) = &app.modal else {
                    return row();
                };
                let Some(c) = all.get(i) else { return row() };
                let on = i == cursor;
                let active = matches!(&c.act, Act::SetMaterial(id) if *id == current_material().id);
                let name = text(&c.label)
                    .size(13)
                    .color(if on { t.text_bright } else { t.text_secondary })
                    .truncate();
                let line = pick_row(on, i)
                    .child(name.grow().min_w(0))
                    .when(active, |n| n.child(small("Active", t.accent)))
                    .when(!c.key.is_empty(), |n| n.child(keycap(c.key)));
                let head = i == 0 || all[i - 1].section != c.section;
                let label = || {
                    let s = text(c.section.to_uppercase())
                        .size(10.5)
                        .weight(600)
                        .color(t.faint);
                    row().h(HEAD_H).px(16).pt(8).child(s)
                };
                col().w_full().when(head, |n| n.child(label())).child(line)
            },
        )
        .w_full()
        .h(h)
    };
    let keys = row()
        .gap(16)
        .child(hint("Select", "↑↓", None))
        .child(hint("Run", "↩", None));
    col()
        .w(580)
        .child(
            row()
                .w_full()
                .pl(20)
                .pr(16)
                .pt(14)
                .pb(10)
                .gap(8)
                .items_center()
                .child(field(&p.query, "Search commands, repositories, or sort…"))
                .child(small(count, t.faint)),
        )
        .child(list)
        .child(foot(keys, hint("Close", "Esc", None)).px(10).pt(8).pb(12))
}

fn merge(app: &SupApp, m: &MergeState) -> Node {
    let t = theme();
    let d = app.details.get(&m.pr.key()).map(|d| &**d);
    let (ok, status) = d.map_or((0, "Loading pull request status…"), merge_status);
    let dot = [t.red, t.amber, t.green][(ok + 1) as usize];
    let boxed = |n: Node| n.w_full().px(12).rounded(10).gap(10).items_center();
    let mut body = col().w_full().px(20).py(20).gap(16);
    body = body.child(
        boxed(row())
            .py(10)
            .bg(t.bg)
            .border(1.0, t.border)
            .child(stack().w(8).h(8).shrink(0.0).rounded(4).bg(dot))
            .child(small(status, t.text)),
    );
    if let Some(auto) = d.and_then(|d| d.auto_merge_request.as_ref()) {
        let how = auto.merge_method.to_lowercase();
        body = body.child(small(
            format!("Auto-merge is already enabled ({how})"),
            t.green_bright,
        ));
    }
    let methods = d.map(allowed_merge_methods).unwrap_or_default();
    let now = m.selected(d);
    if !methods.is_empty() {
        let mut list = col().w_full().gap(6);
        for (i, x) in methods.iter().enumerate() {
            let on = Some(*x) == now;
            let radio = row()
                .w(14)
                .h(14)
                .rounded(7)
                .items_center()
                .justify_center()
                .border(1.0, if on { t.accent } else { t.border_strong })
                .when(on, |n| n.child(stack().w(6).h(6).rounded(3).bg(t.accent)));
            let n = boxed(row())
                .h(36)
                .bg(if on { t.row_selected } else { t.bg })
                .border(1.0, if on { t.accent } else { t.border })
                .child(radio)
                .child(text(x.label).size(13).color(if on {
                    t.text_bright
                } else {
                    t.text_secondary
                }));
            list = list.child(click(n, Act::Pick(i)));
        }
        body = body.child(list);
    }
    let option = |on: bool, label: String, key: &str, act: Act| {
        let left = row()
            .gap(10)
            .items_center()
            .min_w(0)
            .child(check(on))
            .child(small(label, t.text).truncate());
        let key = small(key, t.faint).font(crate::fonts::code());
        click(
            row()
                .w_full()
                .py(4)
                .items_center()
                .justify_between()
                .child(left)
                .child(key),
            act,
        )
    };
    let branch = d
        .map(|d| &d.head_ref_name)
        .filter(|s| !s.is_empty())
        .unwrap_or(&m.pr.head_ref_name);
    let mut opts = col().w_full().gap(4);
    let delete = format!("Delete branch {branch} after merge");
    opts = opts.child(option(
        m.delete_branch,
        delete,
        "b",
        Act::ToggleBranchDelete,
    ));
    opts = opts.child(option(
        m.auto,
        "Enable auto-merge".into(),
        "a",
        Act::ToggleAuto,
    ));
    if d.is_some_and(|d| d.viewer_can_merge_as_admin && d.merge_state_status == "BLOCKED") {
        opts = opts.child(option(
            m.admin,
            "Bypass rules and merge as admin".into(),
            "!",
            Act::ToggleAdmin,
        ));
    }
    body = body.child(opts);
    let end = match m.blocked(d) {
        Some(why) => foot(
            small(why, t.red_bright),
            button("Close", None, Act::CloseModal),
        ),
        None => {
            let label = if m.auto {
                "Enable auto-merge"
            } else {
                "Merge pull request"
            };
            let go = button(label, Some(t.glass_green_pill()), Act::Submit);
            let both = row()
                .gap(8)
                .child(button("Cancel", None, Act::CloseModal))
                .child(go);
            foot(small("↑↓ method · Enter / y confirm", t.faint), both)
        }
    };
    let head = col()
        .w_full()
        .px(24)
        .pt(20)
        .pb(4)
        .gap(4)
        .child(title(&format!("Merge PR #{}", m.pr.number)))
        .child(small(format!("{} · {}", m.pr.title, m.pr.slug()), t.muted).truncate());
    col()
        .w(500)
        .child(head)
        .child(body)
        .child(end.px(24).pt(4).pb(20))
}

fn confirm(what: Confirm, pr: &PR) -> Node {
    let t = theme();
    let n = pr.number;
    let (ask, label, style) = match what {
        Confirm::Approve => (format!("Approve PR #{n}?"), "Approve", t.glass_green_pill()),
        Confirm::Draft => (
            format!("Convert PR #{n} to draft?"),
            "Convert to draft",
            t.glass_amber_pill(),
        ),
        Confirm::Ready => (
            format!("Mark PR #{n} ready for review?"),
            "Mark ready",
            t.glass_amber_pill(),
        ),
        Confirm::Close => (
            format!("Close PR #{n}?"),
            "Close pull request",
            t.glass_red_pill(),
        ),
    };
    col()
        .w(416)
        .px(24)
        .pt(24)
        .pb(20)
        .gap(8)
        .child(title(&ask).size(16))
        .child(text(&pr.title).size(13.5).line_height(1.4).color(t.text))
        .child(small(
            format!("{} · {}", pr.slug(), pr.author_login()),
            t.muted,
        ))
        .child(
            row()
                .w_full()
                .mt(16)
                .gap(8)
                .justify_end()
                .child(button("Cancel", None, Act::CloseModal))
                .child(button(label, Some(style), Act::Submit)),
        )
}

fn comment(c: &CommentState) -> Node {
    let t = theme();
    let changes = c.kind == Write::RequestChanges;
    let (ask, label, style) = match changes {
        true => (
            format!("Request changes on PR #{}", c.pr.number),
            "Request changes",
            t.glass_red_pill(),
        ),
        false => (
            format!("Comment on PR #{}", c.pr.number),
            "Post comment",
            t.glass_green_pill(),
        ),
    };
    let body = editor(&c.body)
        .key("comment")
        .size_full()
        .px(14)
        .py(12)
        .size(13)
        .line_height(1.45)
        .color(t.text_bright)
        .caret_color(t.accent)
        .placeholder("Write a comment… type @ to mention someone")
        .edit_command(complete)
        .on_change(|this: &mut SupApp, e, _| {
            if let Some(Modal::Comment(c)) = &mut this.modal {
                c.typed(e.text);
            }
        });
    let mut names = col()
        .w_full()
        .mt(8)
        .rounded(6)
        .clip()
        .bg(t.bg)
        .border(1.0, t.border);
    for (i, p) in c.matches.iter().enumerate() {
        let n = row()
            .w_full()
            .px(12)
            .py(6)
            .gap(8)
            .items_center()
            .when(i == 0, |n| n.bg(t.row_selected))
            .hover(move |n| n.bg(t.row_hover_bg()))
            .child(
                small(
                    format!("@{}", p.id),
                    if i == 0 { t.accent } else { t.text_bright },
                )
                .weight(600),
            )
            .child(small(&p.name, t.muted));
        names = names.child(click(n, Act::Mention(p.id.clone())));
    }
    let both = row()
        .gap(8)
        .child(button("Cancel", None, Act::CloseModal))
        .child(button(label, Some(style), Act::Submit));
    col()
        .w(560)
        .child(
            col()
                .w_full()
                .px(24)
                .pt(20)
                .pb(12)
                .gap(2)
                .child(title(&ask))
                .child(small(&c.pr.title, t.muted).truncate()),
        )
        .child(
            col()
                .w_full()
                .px(24)
                .pb(16)
                .child(
                    stack()
                        .w_full()
                        .h(184)
                        .rounded(12)
                        .bg(t.chrome_surface())
                        .border(1.0, t.border)
                        .child(body),
                )
                .when(!c.matches.is_empty(), |n| n.child(names)),
        )
        .child(foot(hint("Send", "⌘↩", None), both).px(24).pb(20))
}

fn people(app: &SupApp, s: &PeopleState) -> Node {
    let t = theme();
    // One height, so loading and filtering don't move the card.
    let h = 10.0 * PICK_H + 8.0;
    let vis = s.visible();
    let list = if s.loading && s.options.is_empty() {
        nothing(
            if s.labels {
                "Loading labels…"
            } else {
                "Loading people…"
            }
            .into(),
            h,
        )
    } else if let Some(e) = s.err.as_ref().filter(|_| s.options.is_empty()) {
        nothing(e.clone(), h)
    } else if vis.is_empty() {
        nothing("No matches.".into(), h)
    } else {
        let d = app.details.get(&s.pr.key()).filter(|_| !s.labels);
        let reviews: HashMap<String, String> = d
            .map(|d| latest_reviews(d))
            .unwrap_or_default()
            .into_iter()
            .collect();
        let lines: Vec<_> = vis
            .iter()
            .map(|c| {
                let color = s.colors.get(&c.id).map(|c| label_colors(c).1);
                (
                    (*c).clone(),
                    s.selected.contains(&c.id),
                    color,
                    reviews.get(&c.id).cloned(),
                )
            })
            .collect();
        let cursor = s.cursor;
        rows(
            "pick",
            lines.len(),
            518.0,
            |_, _| PICK_H,
            move |_, i| {
                let (c, on, color, review) = &lines[i];
                let here = i == cursor;
                let mut left = row()
                    .gap(10)
                    .items_center()
                    .grow()
                    .min_w(0)
                    .child(check(*on));
                if let Some(color) = color {
                    left = left.child(stack().w(8).h(8).shrink(0.0).rounded(4).bg(*color));
                }
                let id = text(&c.id).size(13).color(if here {
                    t.text_bright
                } else {
                    t.text_secondary
                });
                left = left
                    .child(id.shrink(0.0).lines(1))
                    .child(small(&c.name, t.muted).truncate().shrink(1.0).min_w(0));
                let mut tags = row().gap(8).items_center();
                if let Some(r) = review {
                    tags = tags.child(match r.as_str() {
                        "APPROVED" => small("Approved", t.green_bright),
                        "CHANGES_REQUESTED" => small("Changes", t.red_bright),
                        _ => small("Commented", t.cyan),
                    });
                }
                tags = tags.when(c.suggested, |n| n.child(small("Suggested", t.amber)));
                tags = tags.when(c.team, |n| n.child(small("Team", t.purple)));
                let n = row()
                    .w_full()
                    .h(PICK_H)
                    .px(16)
                    .gap(12)
                    .items_center()
                    .when(here, |n| n.bg(t.row_selected));
                click(n.child(left).child(tags), Act::Pick(i))
            },
        )
        .w_full()
        .h(h)
    };
    let (add, remove) = s.changes();
    let mut diff = row().gap(8).min_w(0).shrink(1.0);
    if !add.is_empty() {
        diff = diff.child(
            small(format!("+ {}", add.join(", ")), t.green_bright)
                .truncate()
                .max_w(200),
        );
    }
    if !remove.is_empty() {
        diff = diff.child(
            small(format!("− {}", remove.join(", ")), t.red_bright)
                .truncate()
                .max_w(140),
        );
    }
    let save = button("Save", Some(t.glass_green_pill()), Act::Submit);
    let hold = if s.labels {
        "Filter labels…"
    } else {
        "Filter people or teams…"
    };
    col()
        .w(520)
        .child(
            row()
                .w_full()
                .px(20)
                .pt(16)
                .pb(8)
                .items_center()
                .justify_between()
                .child(
                    title(if s.labels {
                        "Labels"
                    } else {
                        "Request reviewers"
                    })
                    .size(15),
                )
                .when(s.loading && !s.options.is_empty(), |n| {
                    n.child(small("Updating…", t.muted))
                }),
        )
        .child(
            row()
                .w(486)
                .mx(16)
                .mb(8)
                .px(14)
                .h(34)
                .rounded(17)
                .items_center()
                .bg(t.chrome_surface())
                .border(1.0, t.border)
                .child(field(&s.query, hold).size(13)),
        )
        .child(list)
        .child(
            foot(
                diff,
                row()
                    .gap(8)
                    .child(button("Cancel", None, Act::CloseModal))
                    .child(save),
            )
            .px(20)
            .pt(12)
            .pb(16),
        )
}

/// The theme and font pickers: a search row, a list and what the keys do.
fn picker(w: f32, p: &Picker, hold: &str, count: String, list: Node, keys: &str) -> Node {
    let t = theme();
    let top = row().w_full().px(18).pt(14).pb(10).gap(8).items_center();
    let top = top
        .child(field(&p.query, hold))
        .child(small(count, t.faint));
    let keys = text(keys).size(11).color(t.faint);
    col()
        .w(w)
        .child(top)
        .child(list)
        .child(row().w_full().px(18).pt(10).pb(14).child(keys))
}

fn theme_picker(p: &Picker, win: Size) -> Node {
    let t = theme();
    let list = themes(&p.query);
    let h = 420.0f32.min(win.h - 220.0).max(120.0);
    let count = format!("{}/{}", list.len(), THEMES.len());
    let body = if list.is_empty() {
        nothing("No matching themes".into(), h)
    } else {
        let cursor = p.cursor;
        rows(
            "pick",
            list.len(),
            458.0,
            |_, _| PICK_H,
            move |_, i| {
                let s = list[i];
                let on = i == cursor;
                let mut dots = row().gap(4).items_center();
                for c in s.swatch_dots() {
                    dots = dots.child(stack().w(7).h(7).rounded(3.5).bg(c));
                }
                let name =
                    text(s.name)
                        .size(13)
                        .color(if on { t.text_bright } else { t.text_secondary });
                let kind = small(if s.is_dark { "Dark" } else { "Light" }, t.faint);
                pick_row(on, i)
                    .child(name)
                    .child(row().gap(12).items_center().child(dots).child(kind.w(28)))
            },
        )
        .w_full()
        .h(h)
    };
    let keys = "j/k · ↑/↓ preview · / search · ↩ apply · Esc revert";
    picker(
        460.0,
        p,
        "Filter themes (dark, light, name)…",
        count,
        body,
        keys,
    )
}

fn font_picker(p: &Picker, target: FontTarget, options: &[String], win: Size) -> Node {
    let t = theme();
    let list: Vec<String> = fonts(options, &p.query).into_iter().cloned().collect();
    let h = 420.0f32.min(win.h - 220.0).max(120.0);
    let count = format!("{}/{}", list.len(), options.len());
    let body = if list.is_empty() {
        nothing("No matching fonts".into(), h)
    } else {
        let cursor = p.cursor;
        rows(
            "pick",
            list.len(),
            458.0,
            |_, _| PICK_H,
            move |_, i| {
                let on = i == cursor;
                let name = text(&list[i]).size(13).color(if on {
                    t.text_bright
                } else {
                    t.text_secondary
                });
                pick_row(on, i).child(name.truncate())
            },
        )
        .w_full()
        .h(h)
    };
    let hold = if target == FontTarget::Code {
        "Filter code fonts…"
    } else {
        "Filter interface fonts…"
    };
    picker(
        460.0,
        p,
        hold,
        count,
        body,
        "↑/↓ preview · ↩ apply · Esc revert",
    )
}

fn feedback(app: &SupApp, f: &FeedbackState) -> Node {
    let t = theme();
    let kinds: Vec<_> = CATEGORIES
        .iter()
        .enumerate()
        .map(|(i, c)| (*c, i == f.category, Act::Category(i)))
        .collect();
    let star = plain_button(
        if app.starred { "Starred" } else { "Star Sup" },
        28.0,
        Act::Star,
    );
    let boxed = |n: Node, h: f32| {
        stack()
            .w_full()
            .h(h)
            .rounded(12)
            .bg(t.chrome_surface())
            .border(1.0, t.border)
            .child(n)
    };
    let summary = input(&f.title)
        .key("fb-title")
        .size_full()
        .px(14)
        .size(13)
        .color(t.text_bright)
        .placeholder("Short summary…")
        .on_change(|this: &mut SupApp, e, _| {
            if let Some(Modal::Feedback(f)) = &mut this.modal {
                (f.title, f.err) = (e.text.to_string(), None);
            }
        });
    let details = editor(&f.details)
        .key("fb-details")
        .size_full()
        .px(14)
        .py(10)
        .size(13)
        .line_height(1.45)
        .color(t.text_bright)
        .placeholder("What happened, or what would make Sup better?")
        .on_change(|this: &mut SupApp, e, _| {
            if let Some(Modal::Feedback(f)) = &mut this.modal {
                f.details = e.text.to_string();
            }
        });
    let send = button(
        if f.sending {
            "Submitting…"
        } else {
            "Submit Issue"
        },
        Some(t.glass_green_pill()),
        Act::Submit,
    )
    .w(112)
    .when(f.title.trim().is_empty(), |n| n.opacity(0.5));
    let left = match &f.err {
        Some(e) => small(e, t.red_bright),
        None => row()
            .items_center()
            .child(hint("Submit", "⌘↩", None))
            .child(text("· Tab next field").size(11).color(t.faint)),
    };
    let note = "Opens an issue in superultrainc/sup with your GitHub account";
    col()
        .w(540)
        .px(24)
        .pt(20)
        .pb(20)
        .gap(12)
        .child(
            col()
                .gap(3)
                .child(title("Send Feedback"))
                .child(small(note, t.muted)),
        )
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(segmented(&kinds, 78.0, 26.0))
                .child(star),
        )
        .child(boxed(summary, 36.0))
        .child(boxed(details, 148.0))
        .child(foot(
            left,
            row()
                .gap(8)
                .child(button("Cancel", None, Act::CloseModal))
                .child(send),
        ))
}

fn step(n: Option<usize>, head: &str, sub: &str, action: Option<(String, bool, Act)>) -> Node {
    let t = theme();
    let mut left = row().gap(12).grow().min_w(0);
    if let Some(n) = n {
        let badge = row()
            .w(20)
            .h(20)
            .shrink(0.0)
            .rounded(10)
            .items_center()
            .justify_center();
        let badge = badge.bg(t.control_bg()).border(1.0, t.border);
        left = left.child(badge.child(text(n.to_string()).size(11).weight(600).color(t.muted)));
    }
    let words = col()
        .grow()
        .min_w(0)
        .gap(2)
        .child(text(head).size(13).color(t.text_bright));
    left = left.child(words.child(text(sub).size(11.5).color(t.muted)));
    let line = row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(12)
        .child(left);
    match action {
        Some((label, done, act)) => {
            let n = row()
                .h(26)
                .px(12)
                .rounded(13)
                .items_center()
                .bg(t.control_bg());
            let n = n.border(1.0, if done { t.blue } else { t.border });
            let label = text(label)
                .size(11.5)
                .color(if done { t.blue } else { t.text_secondary })
                .lines(1);
            line.child(click(n.child(label), act).hover(move |n| n.bg(t.surface_hover)))
        }
        None => line,
    }
}

fn extension(x: &ExtensionState) -> Node {
    let t = theme();
    let b = &x.browser;
    let (name, url) = (&b.name, b.extensions_url);
    let mut steps = col().w_full().gap(14);
    let folder = b.store_url().is_none();
    if folder {
        let (head, sub) = match (b.is_firefox, b.is_safari) {
            (true, _) => (
                format!("Open {url} in {name}"),
                "Paste the copied URL into the address bar",
            ),
            (_, true) => (
                format!("Open {url} in a Chromium browser"),
                "Turn on Developer mode in the top right",
            ),
            _ => (
                format!("Open {url} in {name}"),
                "Paste into the address bar and turn on Developer mode",
            ),
        };
        let label = match (x.copied_url, b.is_safari) {
            (true, _) => "✓ Copied".to_string(),
            (_, true) => "Copy URL".to_string(),
            _ => format!("Open {name}"),
        };
        steps = steps.child(step(
            Some(1),
            &head,
            sub,
            Some((label, x.copied_url, Act::Setup("url"))),
        ));
        let (head, sub) = match b.is_firefox {
            true => (
                "Load manifest.json from the revealed folder",
                "Click Load Temporary Add-on… in Firefox",
            ),
            false => (
                "Drag the extension folder onto that tab",
                "Or click Load unpacked and paste the copied path",
            ),
        };
        let label = if x.copied_path {
            "✓ Copied"
        } else {
            "Copy Path"
        };
        let copy = x
            .path
            .as_ref()
            .map(|_| (label.to_string(), x.copied_path, Act::Setup("path")));
        steps = steps.child(step(Some(2), head, sub, copy));
    } else {
        let head = format!("Add the extension to {name}");
        let go = (format!("Add to {name}"), false, Act::Setup("store"));
        steps = steps.child(step(
            Some(1),
            &head,
            "One click in the Chrome Web Store",
            Some(go),
        ));
    }
    let test = (!b.is_safari).then(|| ("Try a Link".to_string(), false, Act::Setup("try")));
    let note = "Choose Always allow when the browser asks to open Sup";
    steps = steps.child(step(
        Some(if folder { 3 } else { 2 }),
        "Try a GitHub PR link",
        note,
        test,
    ));
    if let Some((_, on)) = &x.claude {
        let sub = match on {
            true => "Rule added to ~/.claude/CLAUDE.md",
            false => "Skip the browser: add this rule to ~/.claude/CLAUDE.md",
        };
        let label = if *on { "Remove Rule" } else { "Add Rule" };
        let line = step(
            None,
            "Claude Code",
            sub,
            Some((label.into(), false, Act::ToggleClaudeRule)),
        );
        steps = steps.child(line.mt(4).pt(16).border_t(1.0, t.border));
    }
    let safari = "Supports Chrome, Helium, Arc, Dia, Brave, Edge, Vivaldi, and Firefox.";
    let mut both = row().gap(8).child(button("Done", None, Act::CloseModal));
    if folder && x.path.is_some() {
        both = both.child(button(
            "Reveal in Finder",
            Some(t.glass_accent_pill()),
            Act::RevealExtension,
        ));
    }
    col()
        .w(540)
        .px(24)
        .py(20)
        .gap(16)
        .child(
            col()
                .gap(3)
                .child(title("Open GitHub PR Links in Sup"))
                .child(small(
                    "Works from Slack, Calendar, Mail, and Terminal",
                    t.muted,
                ))
                .when(b.is_safari, |n| {
                    n.child(text(safari).size(11.5).color(t.muted))
                }),
        )
        .child(steps)
        .when(x.err.is_some(), |n| {
            n.child(small(x.err.as_deref().unwrap_or(""), t.red_bright))
        })
        .child(foot(text("Esc to close").size(11).color(t.faint), both))
}

fn help(q: &str, win: Size) -> Node {
    let t = theme();
    let want = q.trim().to_lowercase();
    let mut all = col().w_full().px(16).pb(16).gap(20);
    let mut any = false;
    for (section, items) in HELP {
        let hit = |i: &&(&str, &str, &str)| {
            format!("{} {} {} {section}", i.0, i.1, i.2)
                .to_lowercase()
                .contains(&want)
        };
        let shown: Vec<_> = items.iter().filter(hit).collect();
        if shown.is_empty() {
            continue;
        }
        any = true;
        let mut card = col()
            .w_full()
            .rounded(16)
            .bg(t.chrome_surface())
            .border(1.0, t.border);
        for (i, (label, key, _)) in shown.into_iter().enumerate() {
            let cap = row()
                .w(88)
                .h(26)
                .rounded(8)
                .items_center()
                .justify_center()
                .bg(t.keycap_fill());
            let cap = cap
                .border(1.0, t.keycap_border())
                .child(text(*key).size(11.5).color(t.muted));
            let line = row()
                .w_full()
                .h(42)
                .pl(16)
                .pr(8)
                .items_center()
                .justify_between();
            card = card
                .when(i > 0, |n| n.child(stack().w(454).mx(16).h(1).bg(t.divider)))
                .child(line.child(text(*label).size(13).color(t.text)).child(cap));
        }
        let head = text(*section).size(12.5).weight(600).color(t.muted).ml(4);
        all = all.child(col().w_full().gap(8).child(head).child(card));
    }
    if !any {
        all = all.child(nothing(format!("No shortcuts match \"{q}\""), 80.0));
    }
    let find = row()
        .w(486)
        .mx(16)
        .mb(14)
        .px(14)
        .h(34)
        .rounded(17)
        .items_center();
    let find = find
        .bg(t.chrome_surface())
        .border(1.0, t.border)
        .child(field(q, "Search shortcuts…").size(13));
    let close = icon_button(
        "close-help",
        symbol("xmark").size(11).weight(600).color(t.muted),
        "Close",
        Act::CloseModal,
    );
    col()
        .w(520)
        .h(580.0f32.min(win.h - 60.0))
        .child(
            row()
                .w_full()
                .pl(20)
                .pr(12)
                .pt(12)
                .pb(8)
                .items_center()
                .justify_between()
                .child(title("Keyboard Shortcuts"))
                .child(close),
        )
        .child(find)
        .child(
            col()
                .key("help-list")
                .w_full()
                .grow()
                .min_h(0)
                .scroll_y()
                .indicators()
                .child(all),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_start_after_a_space_or_bracket() {
        assert_eq!(mention_start("hi @al", 6), Some(4));
        assert_eq!(mention_start("(@al", 4), Some(2));
        assert_eq!(mention_start("@", 1), Some(1));
        assert_eq!(mention_start("me@al", 5), None);
        assert_eq!(mention_start("hi al", 5), None);
    }

    #[test]
    fn completing_replaces_what_was_typed() {
        MENTION.with(|m| *m.borrow_mut() = Some("aparker".into()));
        let e = complete("hi @al", 6..6, "insertTab:").unwrap();
        assert_eq!(
            (e.range, e.replacement.as_str(), e.selection),
            (4..6, "aparker ", 12..12)
        );
        assert!(complete("hi @al", 6..6, "insertTab:").is_none());
    }

    #[test]
    fn the_caret_follows_an_edit() {
        assert_eq!(caret_after("hi there", "hi @there"), 4);
        assert_eq!(caret_after("", "é"), 2);
        assert_eq!(caret_after("ab", "a"), 1);
    }
}
