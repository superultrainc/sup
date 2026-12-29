//! Stage d modals & actions: Command Palette (ctrl+k / cmd+k), Merge Modal (m),
//! Confirm Modal (A/W/X), Comment/Request-Changes Modal (M/D with @-completion), and the reviewer and label pickers (r, l).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    ScrollHandle, SharedString, SpringAnimation, SpringConfig, Styled, div, ease_out_quint,
    prelude::*, px,
};

use crate::assets::{check_icon, spinner_icon};
use crate::github::{RepoLabel, ReviewerCandidate, format_byte_size};
use crate::model::{PR, PrDetail, get_requested_reviewer_names, login};
use crate::open_in::OpenIn;
use crate::sort::SortColumn;
use crate::theme::{
    THEMES, TRANSPARENT, Theme, ThemeSpec, current_theme, hex, label_colors, with_alpha,
};
use crate::ui::SupApp;
use crate::ui::pr_view::{PrTab, latest_review_states};
use crate::ui::squircle::{
    inset_capsule_bevel, squircle_border, squircle_fill, squircle_hover_fill, squircle_surface,
};
use crate::ui::star_fx::{
    StarBurstOrigin, active_samples as active_star_samples, animated_star_icon, star_pill_shimmer,
};
use crate::ui::text_input::{FieldStyle, InputId, TextInputState, text_field};

fn modal_shadow() -> Vec<gpui::BoxShadow> {
    current_theme().modal_shadow()
}

// ---------------------------------------------------------------------------
// Merge logic (ported 1:1 from merge.go)
// ---------------------------------------------------------------------------

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MergeMethod {
    pub id: &'static str,
    pub label: &'static str,
}

pub const ALL_MERGE_METHODS: [MergeMethod; 3] = [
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

pub fn branch_allows(d: &PrDetail, method_id: &str) -> bool {
    let Some(b) = d.base_ref.as_ref() else {
        return true;
    };
    if method_id == "MERGE"
        && b.branch_protection_rule
            .as_ref()
            .is_some_and(|r| r.requires_linear_history)
    {
        return false;
    }
    for r in &b.rules.nodes {
        if r.kind == "REQUIRED_LINEAR_HISTORY" && method_id == "MERGE" {
            return false;
        }
        if r.kind == "PULL_REQUEST"
            && let Some(params) = &r.parameters
            && !params.allowed_merge_methods.is_empty()
            && !params.allowed_merge_methods.iter().any(|m| m == method_id)
        {
            return false;
        }
    }
    true
}

pub fn allowed_merge_methods(d: &PrDetail) -> Vec<MergeMethod> {
    let mut out = Vec::new();
    for m in ALL_MERGE_METHODS {
        let repo_ok = match m.id {
            "SQUASH" => d.repository.squash_merge_allowed,
            "MERGE" => d.repository.merge_commit_allowed,
            "REBASE" => d.repository.rebase_merge_allowed,
            _ => false,
        };
        if repo_ok && branch_allows(d, m.id) {
            out.push(m);
        }
    }
    out
}

pub fn merge_state(d: &PrDetail) -> (i8, &'static str) {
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

#[derive(Clone, Debug)]
pub struct MergeModalState {
    pub pr: PR,
    pub method: String,
    pub delete_branch: bool,
    pub auto: bool,
    pub admin: bool,
}

impl MergeModalState {
    pub fn new(pr: PR, detail: Option<&PrDetail>) -> Self {
        let mut s = Self {
            pr,
            method: String::new(),
            delete_branch: true,
            auto: false,
            admin: false,
        };
        if let Some(d) = detail {
            s.method = d.repository.viewer_default_merge_method.clone();
            s.auto = d.merge_state_status == "BLOCKED" && !d.viewer_can_merge_as_admin;
        }
        s
    }

    pub fn selected_method(&self, detail: Option<&PrDetail>) -> Option<MergeMethod> {
        let d = detail?;
        let methods = allowed_merge_methods(d);
        let want = if self.method.is_empty() {
            d.repository.viewer_default_merge_method.as_str()
        } else {
            self.method.as_str()
        };
        methods
            .iter()
            .copied()
            .find(|m| m.id == want)
            .or_else(|| methods.first().copied())
    }

    pub fn block_reason(&self, detail: Option<&PrDetail>) -> Option<String> {
        let Some(d) = detail else {
            return Some("Loading pull request…".to_string());
        };
        if d.state != "OPEN" {
            return Some(format!("This pull request is {}", d.state.to_lowercase()));
        }
        if d.is_draft {
            return Some("Draft: press W to mark it ready for review first".to_string());
        }
        if self.selected_method(Some(d)).is_none() {
            return Some("This repository doesn't allow any merge method you can use".to_string());
        }
        match d.merge_state_status.as_str() {
            "DIRTY" => Some("Resolve conflicts before merging".to_string()),
            "BLOCKED" if !self.auto && !self.admin => {
                Some("Blocked: enable auto-merge (a) or bypass as admin (!)".to_string())
            }
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Confirm Modal (Approve, Draft/Ready, Close)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ConfirmModalState {
    pub action: String, // "approve", "draft", "ready", "close"
    pub pr: PR,
}

impl ConfirmModalState {
    pub fn title(&self) -> String {
        match self.action.as_str() {
            "approve" => format!("Approve PR #{}?", self.pr.number),
            "draft" => format!("Convert PR #{} to draft?", self.pr.number),
            "ready" => format!("Mark PR #{} ready for review?", self.pr.number),
            "close" => format!("Close PR #{}?", self.pr.number),
            _ => format!("Confirm action on PR #{}?", self.pr.number),
        }
    }

    pub fn button_label(&self) -> &'static str {
        match self.action.as_str() {
            "approve" => "Approve",
            "draft" => "Convert to draft",
            "ready" => "Mark ready",
            "close" => "Close pull request",
            _ => "Confirm",
        }
    }
}

// ---------------------------------------------------------------------------
// Comment / Request Changes Modal (with @-mention completion)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct CommentModalState {
    pub action: String, // "comment" or "request-changes"
    pub pr: PR,
    pub input: TextInputState,
    pub people: Vec<ReviewerCandidate>,
    pub matches: Vec<ReviewerCandidate>,
    pub pick: usize,
}

impl CommentModalState {
    pub fn new(action: String, pr: PR, draft: String) -> Self {
        Self {
            action,
            pr,
            input: TextInputState::multiline(draft),
            people: Vec::new(),
            matches: Vec::new(),
            pick: 0,
        }
    }

    pub fn set_people(
        &mut self,
        cands: Vec<ReviewerCandidate>,
        d: Option<&PrDetail>,
        current_user: &str,
    ) {
        let mut seen = HashSet::new();
        if !current_user.is_empty() {
            seen.insert(current_user.to_string());
        }
        let mut out = Vec::new();
        let mut add = |id: String, team: bool| {
            if !id.is_empty() && seen.insert(id.clone()) {
                out.push(ReviewerCandidate {
                    id,
                    name: String::new(),
                    team,
                    suggested: false,
                });
            }
        };
        add(self.pr.author_login().to_string(), false);
        if let Some(d) = d {
            for c in &d.comments.nodes {
                add(login(&c.author).to_string(), false);
            }
            for r in &d.reviews.nodes {
                add(login(&r.author).to_string(), false);
            }
            for t in &d.review_threads.nodes {
                for c in &t.comments.nodes {
                    add(login(&c.author).to_string(), false);
                }
            }
        }
        let names: HashMap<&str, &str> = cands
            .iter()
            .map(|c| (c.id.as_str(), c.name.as_str()))
            .collect();
        for p in &mut out {
            if let Some(n) = names.get(p.id.as_str()) {
                p.name = (*n).to_string();
            }
        }
        for c in cands {
            if !c.id.is_empty() && seen.insert(c.id.clone()) {
                out.push(c);
            }
        }
        self.people = out;
        self.refresh_mentions();
    }

    pub fn mention_query(&self) -> Option<(&str, usize, usize)> {
        let cur = self.input.cursor.min(self.input.text.len());
        let bytes = self.input.text.as_bytes();
        let mut i = cur;
        while i > 0 && is_login_byte(bytes[i - 1]) {
            i -= 1;
        }
        if i == 0 || bytes[i - 1] != b'@' {
            return None;
        }
        if i >= 2 {
            let prev = bytes[i - 2] as char;
            if !prev.is_whitespace() && !matches!(prev, '(' | '[' | '{' | '"' | '\'') {
                return None;
            }
        }
        Some((&self.input.text[i..cur], i, cur))
    }

    pub fn refresh_mentions(&mut self) {
        self.matches.clear();
        self.pick = 0;
        let Some((q, _, _)) = self.mention_query() else {
            return;
        };
        let ql = q.to_lowercase();
        let mut prefix = Vec::new();
        let mut rest = Vec::new();
        for c in &self.people {
            let id_l = c.id.to_lowercase();
            if id_l.starts_with(&ql) {
                prefix.push(c.clone());
            } else if id_l.contains(&ql) || c.name.to_lowercase().contains(&ql) {
                rest.push(c.clone());
            }
        }
        prefix.extend(rest);
        prefix.truncate(5);
        self.matches = prefix;
    }

    pub fn accept_mention(&mut self) {
        let Some((_, start, end)) = self.mention_query() else {
            return;
        };
        let Some(chosen) = self.matches.get(self.pick).cloned() else {
            return;
        };
        let replacement = format!("{} ", chosen.id);
        self.input.replace_range(start..end, &replacement);
        self.matches.clear();
        self.pick = 0;
    }
}

fn is_login_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'/' | b'_')
}

// ---------------------------------------------------------------------------
// Reviewer and label picker (r and l in PR view)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerKind {
    Reviewers,
    Labels,
}

#[derive(Clone, Debug)]
pub struct PickerModalState {
    pub kind: PickerKind,
    /// Label colours by name.
    pub colors: HashMap<String, String>,
    pub pr: PR,
    pub loading: bool,
    pub stale: bool,
    pub err: Option<String>,
    pub cands: Vec<ReviewerCandidate>,
    pub input: TextInputState,
    pub cursor: usize,
    pub selected: HashSet<String>,
    pub initial: HashSet<String>,
}

impl PickerModalState {
    pub fn new(pr: PR, detail: Option<&PrDetail>, cached: Vec<ReviewerCandidate>) -> Self {
        let mut initial = HashSet::new();
        if let Some(d) = detail {
            for rr in &d.review_requests.nodes {
                if let Some(r) = &rr.requested_reviewer {
                    if !r.login.is_empty() {
                        initial.insert(r.login.clone());
                    } else if !r.slug.is_empty() {
                        initial.insert(format!("{}/{}", pr.repository.owner.login, r.slug));
                    }
                }
            }
        } else {
            for n in get_requested_reviewer_names(&pr).split_whitespace() {
                initial.insert(n.to_string());
            }
        }
        let selected = initial.clone();
        let mut st = Self {
            kind: PickerKind::Reviewers,
            colors: HashMap::new(),
            pr: pr.clone(),
            loading: cached.is_empty(),
            stale: !cached.is_empty(),
            err: None,
            cands: Vec::new(),
            input: TextInputState::single_line(),
            cursor: 0,
            selected,
            initial,
        };
        if !cached.is_empty() {
            let (latest, _) = detail.map(latest_review_states).unwrap_or_default();
            st.set_candidates(cached, pr.author_login(), &latest);
            st.stale = true;
        }
        st
    }

    /// Picks among the repository's labels, starting from the ones on the PR.
    pub fn labels(pr: PR, detail: &PrDetail) -> Self {
        let on = &detail.labels.nodes;
        let initial: HashSet<String> = on.iter().map(|l| l.name.clone()).collect();
        Self {
            kind: PickerKind::Labels,
            colors: on
                .iter()
                .map(|l| (l.name.clone(), l.color.clone()))
                .collect(),
            pr,
            loading: true,
            stale: false,
            err: None,
            cands: Vec::new(),
            input: TextInputState::single_line(),
            cursor: 0,
            selected: initial.clone(),
            initial,
        }
    }

    pub fn set_labels(&mut self, labels: Vec<RepoLabel>) {
        let mut cands = Vec::new();
        for l in labels {
            self.colors.insert(l.name.clone(), l.color);
            cands.push(ReviewerCandidate {
                id: l.name,
                name: l.description,
                team: false,
                suggested: false,
            });
        }
        self.set_candidates(cands, "", &HashMap::new());
    }

    pub fn set_candidates(
        &mut self,
        cands: Vec<ReviewerCandidate>,
        author: &str,
        reviewed: &HashMap<String, String>,
    ) {
        let mut seen = HashSet::new();
        let mut filtered: Vec<ReviewerCandidate> = Vec::new();
        for c in cands {
            if c.id != author && seen.insert(c.id.clone()) {
                filtered.push(c);
            }
        }
        for id in &self.initial {
            if seen.insert(id.clone()) {
                filtered.push(ReviewerCandidate {
                    id: id.clone(),
                    name: String::new(),
                    team: self.kind == PickerKind::Reviewers && id.contains('/'),
                    suggested: false,
                });
            }
        }
        let initial = &self.initial;
        filtered.sort_by(|a, b| {
            let rank = |c: &ReviewerCandidate| -> u8 {
                if initial.contains(&c.id) {
                    0
                } else if c.suggested {
                    1
                } else if reviewed.contains_key(&c.id) {
                    2
                } else if c.team {
                    4
                } else {
                    3
                }
            };
            rank(a)
                .cmp(&rank(b))
                .then_with(|| a.id.to_lowercase().cmp(&b.id.to_lowercase()))
        });
        self.cands = filtered;
        self.loading = false;
        self.stale = false;
        self.clamp_cursor();
    }

    pub fn visible(&self) -> Vec<ReviewerCandidate> {
        let q = self.input.as_str().trim().to_lowercase();
        if q.is_empty() {
            return self.cands.clone();
        }
        self.cands
            .iter()
            .filter(|c| c.id.to_lowercase().contains(&q) || c.name.to_lowercase().contains(&q))
            .cloned()
            .collect()
    }

    pub fn clamp_cursor(&mut self) {
        let len = self.visible().len();
        if len == 0 {
            self.cursor = 0;
        } else if self.cursor >= len {
            self.cursor = len - 1;
        }
    }

    pub fn changes(&self) -> (Vec<String>, Vec<String>) {
        let mut add: Vec<String> = self
            .selected
            .iter()
            .filter(|id| !self.initial.contains(*id))
            .cloned()
            .collect();
        let mut remove: Vec<String> = self
            .initial
            .iter()
            .filter(|id| !self.selected.contains(*id))
            .cloned()
            .collect();
        add.sort();
        remove.sort();
        (add, remove)
    }
}

// ---------------------------------------------------------------------------
// Command Palette (ctrl+k / cmd+k)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum PaletteAction {
    OpenPr,
    OpenDiff,
    CheckoutPr,
    MergePr,
    ApprovePr,
    ApproveWorkflows,
    RequestChanges,
    CommentPr,
    ToggleDraft,
    ClosePr,
    EditReviewers,
    EditLabels,
    OpenInBrowser,
    OpenIn(OpenIn),
    OpenAllInBrowser,
    CopyLink,
    Refresh,
    TogglePreview,
    CycleStatus,
    CycleRepo,
    ToggleMyPrs,
    ToggleMyReviews,
    ClearFilters,
    SortBy(SortColumn),
    JumpRepo(Option<usize>),
    SwitchTab(PrTab),
    CycleDiffLayout,
    ToggleWrap,
    OpenGallery,
    OpenThemePicker,
    OpenFontPicker(FontTarget),
    SelectTheme(&'static str),
    SelectMaterial(&'static str),
    ToggleMatchIconTheme,
    OpenBrowserExtension,
    RestoreDefaultBrowser,
    OpenFeedback,
    StarSupRepo,
    CheckForUpdates,
    SignOutGithub,
    ToggleHelp,
    Quit,
}

#[derive(Clone, Debug)]
pub enum UpdatePhase {
    Checking {
        current: String,
    },
    UpToDate {
        current: String,
    },
    Available {
        current: String,
        release: crate::updater::ReleaseInfo,
        target_issue: Option<String>,
    },
    Downloading {
        release: crate::updater::ReleaseInfo,
        downloaded: u64,
        total: u64,
    },
    Verifying {
        release: crate::updater::ReleaseInfo,
        status: String,
    },
    Installing {
        release: crate::updater::ReleaseInfo,
    },
    Error {
        message: String,
        release: Option<crate::updater::ReleaseInfo>,
    },
}

#[derive(Clone, Debug)]
pub struct UpdateModalState {
    pub phase: UpdatePhase,
    pub closing: bool,
}

impl UpdateModalState {
    pub fn checking(current: String) -> Self {
        Self {
            phase: UpdatePhase::Checking { current },
            closing: false,
        }
    }

    pub fn available(
        current: String,
        release: crate::updater::ReleaseInfo,
        target_issue: Option<String>,
    ) -> Self {
        Self {
            phase: UpdatePhase::Available {
                current,
                release,
                target_issue,
            },
            closing: false,
        }
    }

    pub fn with_phase(phase: UpdatePhase) -> Self {
        Self {
            phase,
            closing: false,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FeedbackCategory {
    Bug,
    Feature,
    Feedback,
}

impl FeedbackCategory {
    pub const ALL: [Self; 3] = [Self::Bug, Self::Feature, Self::Feedback];

    pub fn label(self) -> &'static str {
        match self {
            Self::Bug => "Bug",
            Self::Feature => "Feature",
            Self::Feedback => "Feedback",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FeedbackFocus {
    Title,
    Details,
}

#[derive(Clone, Debug)]
pub struct FeedbackModalState {
    pub category: FeedbackCategory,
    pub title: TextInputState,
    pub details: TextInputState,
    pub focus: FeedbackFocus,
    pub submitting: bool,
    /// The issue number once GitHub has it; shown briefly before the modal closes.
    pub sent: Option<u64>,
    pub err: Option<String>,
}

impl FeedbackModalState {
    /// The report is on its way, so its text can't change any more.
    pub fn busy(&self) -> bool {
        self.submitting || self.sent.is_some()
    }

    pub fn is_blank(&self) -> bool {
        self.title.text.trim().is_empty() && self.details.text.trim().is_empty()
    }

    pub fn new() -> Self {
        Self {
            category: FeedbackCategory::Feedback,
            title: TextInputState::single_line(),
            details: TextInputState::multiline(String::new()),
            focus: FeedbackFocus::Title,
            submitting: false,
            sent: None,
            err: None,
        }
    }

    pub fn active_input_mut(&mut self) -> &mut TextInputState {
        match self.focus {
            FeedbackFocus::Title => &mut self.title,
            FeedbackFocus::Details => &mut self.details,
        }
    }
}

impl Default for FeedbackModalState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FontTarget {
    Code,
    Ui,
}

#[derive(Clone, Debug)]
pub struct FontModalState {
    pub target: FontTarget,
    pub input: TextInputState,
    pub search_focused: bool,
    pub cursor: usize,
    pub previous_code_id: String,
    pub previous_ui_id: String,
    pub code_options: Vec<crate::fonts::FontOption>,
    pub ui_options: Vec<crate::fonts::FontOption>,
}

impl FontModalState {
    pub fn new(target: FontTarget) -> Self {
        let code_options = crate::fonts::code_font_options();
        let ui_options = crate::fonts::ui_font_options();
        let previous_code_id = crate::fonts::current_code_font_id();
        let previous_ui_id = crate::fonts::current_ui_font_id();
        let mut st = Self {
            target,
            input: TextInputState::single_line(),
            search_focused: false,
            cursor: 0,
            previous_code_id,
            previous_ui_id,
            code_options,
            ui_options,
        };
        st.sync_cursor_to_active();
        st
    }

    pub fn active_options(&self) -> &[crate::fonts::FontOption] {
        match self.target {
            FontTarget::Code => &self.code_options,
            FontTarget::Ui => &self.ui_options,
        }
    }

    pub fn sync_cursor_to_active(&mut self) {
        let active_id = match self.target {
            FontTarget::Code => crate::fonts::current_code_font_id(),
            FontTarget::Ui => crate::fonts::current_ui_font_id(),
        };
        let list = self.filtered();
        self.cursor = list.iter().position(|o| o.id == active_id).unwrap_or(0);
    }

    pub fn filtered(&self) -> Vec<&crate::fonts::FontOption> {
        let q = self.input.as_str().trim().to_ascii_lowercase();
        let opts = self.active_options();
        if q.is_empty() {
            return opts.iter().collect();
        }
        opts.iter()
            .filter(|o| {
                o.name.to_ascii_lowercase().contains(&q)
                    || o.id.contains(&q)
                    || o.family.as_ref().to_ascii_lowercase().contains(&q)
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct ThemeModalState {
    pub input: TextInputState,
    pub search_focused: bool,
    pub cursor: usize,
    pub previous_id: String,
}

impl ThemeModalState {
    pub fn new() -> Self {
        let cur = current_theme();
        let idx = THEMES.iter().position(|s| s.id == cur.id).unwrap_or(0);
        Self {
            input: TextInputState::single_line(),
            search_focused: false,
            cursor: idx,
            previous_id: cur.id.to_string(),
        }
    }

    pub fn filtered(&self) -> Vec<&'static ThemeSpec> {
        let q = self.input.as_str().trim().to_lowercase();
        if q.is_empty() {
            return THEMES.iter().collect();
        }
        THEMES
            .iter()
            .filter(|s| {
                let mode = if s.is_dark { "dark" } else { "light" };
                s.name.to_lowercase().contains(&q) || s.id.contains(&q) || mode.contains(&q)
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct PaletteItem {
    pub section: &'static str,
    pub label: String,
    pub shortcut: &'static str,
    pub action: PaletteAction,
}

/// Fixed, so the palette keeps its size while you type or scroll. Cuts a row at the bottom edge,
/// which shows there is more.
const PALETTE_LIST_H: f32 = 424.0;
/// Space above the palette, its search field and footer, and a margin below.
const PALETTE_CHROME_H: f32 = 204.0;

#[derive(Clone, Debug)]
pub struct PaletteState {
    pub input: TextInputState,
    pub cursor: usize,
    pub scroll: ScrollHandle,
    pub is_default_browser: bool,
    pub fallback_browser_name: String,
}

impl PaletteState {
    pub fn new() -> Self {
        Self {
            input: TextInputState::single_line(),
            cursor: 0,
            scroll: ScrollHandle::new(),
            is_default_browser: crate::url_handler::is_sup_default_browser(),
            fallback_browser_name: crate::url_handler::fallback_browser_name(),
        }
    }
}

impl PaletteState {
    pub fn select(&mut self, ix: usize) {
        self.cursor = ix;
        self.scroll.scroll_to_item(ix);
    }

    pub fn select_first(&mut self) {
        self.cursor = 0;
        self.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
    }
}

impl Default for PaletteState {
    fn default() -> Self {
        Self::new()
    }
}

pub fn build_palette_items(app: &SupApp, query: &str) -> Vec<PaletteItem> {
    let q = query.trim().to_lowercase();
    let in_detail = app.detail_open;
    let cur_pr = app.current_pr();
    let draft_label = if cur_pr.as_ref().is_some_and(|p| p.is_draft) {
        "Mark ready for review"
    } else {
        "Convert to draft"
    };

    let mut actions = Vec::new();
    if cur_pr.is_some() {
        if !in_detail {
            actions.push(PaletteItem {
                section: "Actions",
                label: "Open pull request".into(),
                shortcut: "↩",
                action: PaletteAction::OpenPr,
            });
            actions.push(PaletteItem {
                section: "Actions",
                label: "Open diff (Files changed)".into(),
                shortcut: "D",
                action: PaletteAction::OpenDiff,
            });
        }
        actions.push(PaletteItem {
            section: "Actions",
            label: "Checkout PR locally".into(),
            shortcut: "",
            action: PaletteAction::CheckoutPr,
        });
        actions.push(PaletteItem {
            section: "Actions",
            label: "Merge pull request".into(),
            shortcut: "M",
            action: PaletteAction::MergePr,
        });
        actions.push(PaletteItem {
            section: "Actions",
            label: "Approve pull request".into(),
            shortcut: "⇧A",
            action: PaletteAction::ApprovePr,
        });
        if in_detail && !app.runs_to_approve().is_empty() {
            actions.push(PaletteItem {
                section: "Actions",
                label: "Approve workflows to run".into(),
                shortcut: "",
                action: PaletteAction::ApproveWorkflows,
            });
        }
        actions.push(PaletteItem {
            section: "Actions",
            label: "Request changes".into(),
            shortcut: "⇧D",
            action: PaletteAction::RequestChanges,
        });
        actions.push(PaletteItem {
            section: "Actions",
            label: "Comment on pull request".into(),
            shortcut: "⇧M",
            action: PaletteAction::CommentPr,
        });
        if in_detail {
            actions.push(PaletteItem {
                section: "Actions",
                label: "Edit reviewers".into(),
                shortcut: "R",
                action: PaletteAction::EditReviewers,
            });
            actions.push(PaletteItem {
                section: "Actions",
                label: "Edit labels".into(),
                shortcut: "L",
                action: PaletteAction::EditLabels,
            });
            actions.push(PaletteItem {
                section: "Actions",
                label: "View images full size".into(),
                shortcut: "I",
                action: PaletteAction::OpenGallery,
            });
        }
        actions.push(PaletteItem {
            section: "Actions",
            label: draft_label.into(),
            shortcut: "⇧W",
            action: PaletteAction::ToggleDraft,
        });
        actions.push(PaletteItem {
            section: "Actions",
            label: "Close pull request".into(),
            shortcut: "⇧X",
            action: PaletteAction::ClosePr,
        });
        actions.push(PaletteItem {
            section: "Actions",
            label: "Open in browser".into(),
            shortcut: "O",
            action: PaletteAction::OpenInBrowser,
        });
        let preferred = OpenIn::preferred();
        for &to in OpenIn::installed() {
            actions.push(PaletteItem {
                section: "Actions",
                label: format!("Open in {}", to.name()),
                shortcut: if Some(to) == preferred { "E" } else { "" },
                action: PaletteAction::OpenIn(to),
            });
        }
        actions.push(PaletteItem {
            section: "Actions",
            label: "Copy PR link".into(),
            shortcut: "C",
            action: PaletteAction::CopyLink,
        });
    }

    if in_detail {
        actions.push(PaletteItem {
            section: "View",
            label: "Switch to Conversation tab".into(),
            shortcut: "1",
            action: PaletteAction::SwitchTab(PrTab::Conversation),
        });
        actions.push(PaletteItem {
            section: "View",
            label: "Switch to Files changed tab".into(),
            shortcut: "2",
            action: PaletteAction::SwitchTab(PrTab::Files),
        });
        actions.push(PaletteItem {
            section: "View",
            label: "Switch to Commits tab".into(),
            shortcut: "3",
            action: PaletteAction::SwitchTab(PrTab::Commits),
        });
        actions.push(PaletteItem {
            section: "View",
            label: "Switch to Checks tab".into(),
            shortcut: "4",
            action: PaletteAction::SwitchTab(PrTab::Checks),
        });
        actions.push(PaletteItem {
            section: "View",
            label: "Cycle diff layout (auto / split / unified)".into(),
            shortcut: "s",
            action: PaletteAction::CycleDiffLayout,
        });
        actions.push(PaletteItem {
            section: "View",
            label: "Toggle line wrap".into(),
            shortcut: "w",
            action: PaletteAction::ToggleWrap,
        });
    } else {
        actions.push(PaletteItem {
            section: "Actions",
            label: "Open all filtered PRs in browser".into(),
            shortcut: "⇧O",
            action: PaletteAction::OpenAllInBrowser,
        });
        actions.push(PaletteItem {
            section: "Filter",
            label: "Toggle preview pane".into(),
            shortcut: "Space",
            action: PaletteAction::TogglePreview,
        });
        actions.push(PaletteItem {
            section: "Filter",
            label: "My pull requests".into(),
            shortcut: "a",
            action: PaletteAction::ToggleMyPrs,
        });
        actions.push(PaletteItem {
            section: "Filter",
            label: "My review requests".into(),
            shortcut: "r",
            action: PaletteAction::ToggleMyReviews,
        });
        actions.push(PaletteItem {
            section: "Filter",
            label: "Cycle status filter".into(),
            shortcut: "s",
            action: PaletteAction::CycleStatus,
        });
        actions.push(PaletteItem {
            section: "Filter",
            label: "Cycle repository filter".into(),
            shortcut: "p",
            action: PaletteAction::CycleRepo,
        });
        if app.filter.is_active() {
            actions.push(PaletteItem {
                section: "Filter",
                label: "Clear all filters".into(),
                shortcut: "Esc",
                action: PaletteAction::ClearFilters,
            });
        }
    }

    actions.push(PaletteItem {
        section: "Appearance",
        label: format!("Switch theme… ({})", current_theme().name),
        shortcut: "t",
        action: PaletteAction::OpenThemePicker,
    });
    actions.push(PaletteItem {
        section: "Appearance",
        label: format!(
            "Change code font… ({})",
            crate::fonts::current_code_font_name()
        ),
        shortcut: "",
        action: PaletteAction::OpenFontPicker(FontTarget::Code),
    });
    actions.push(PaletteItem {
        section: "Appearance",
        label: format!(
            "Change interface font… ({})",
            crate::fonts::current_ui_font_name()
        ),
        shortcut: "",
        action: PaletteAction::OpenFontPicker(FontTarget::Ui),
    });
    actions.push(PaletteItem {
        section: "Appearance",
        label: "Match app icon to theme".into(),
        shortcut: "",
        action: PaletteAction::ToggleMatchIconTheme,
    });
    for mat in crate::theme::WINDOW_MATERIALS {
        actions.push(PaletteItem {
            section: "Appearance",
            label: format!("Material: {}", mat.name),
            shortcut: "",
            action: PaletteAction::SelectMaterial(mat.id),
        });
    }
    if !q.is_empty() {
        for spec in THEMES {
            actions.push(PaletteItem {
                section: if spec.is_dark {
                    "Themes · Dark"
                } else {
                    "Themes · Light"
                },
                label: format!("Theme: {}", spec.name),
                shortcut: "",
                action: PaletteAction::SelectTheme(spec.id),
            });
        }
    }
    let (is_def_browser, fallback_name): (bool, String) = if let Some(pal) = app.palette.as_ref() {
        (pal.is_default_browser, pal.fallback_browser_name.clone())
    } else {
        (
            crate::url_handler::is_sup_default_browser(),
            crate::url_handler::fallback_browser_name(),
        )
    };
    if is_def_browser {
        actions.push(PaletteItem {
            section: "GitHub Links",
            label: format!("Restore {fallback_name} as default browser"),
            shortcut: "",
            action: PaletteAction::RestoreDefaultBrowser,
        });
    }
    actions.push(PaletteItem {
        section: "Sup",
        label: if let Some(rel) = &app.available_update {
            format!("Check for Updates… (v{} available)", rel.version)
        } else {
            "Check for Updates…".into()
        },
        shortcut: "",
        action: PaletteAction::CheckForUpdates,
    });
    actions.push(PaletteItem {
        section: "Sup",
        label: "Open GitHub PR links in Sup (browser extension, Claude Code)…".into(),
        shortcut: "",
        action: PaletteAction::OpenBrowserExtension,
    });
    actions.push(PaletteItem {
        section: "Sup",
        label: "Send feedback (create issue in superultrainc/sup)…".into(),
        shortcut: "",
        action: PaletteAction::OpenFeedback,
    });
    actions.push(PaletteItem {
        section: "Sup",
        label: if app.sup_starred {
            "Starred superultrainc/sup ★".into()
        } else {
            "Star superultrainc/sup on GitHub ★".into()
        },
        shortcut: "",
        action: PaletteAction::StarSupRepo,
    });
    if crate::github::has_oauth_token() {
        actions.push(PaletteItem {
            section: "Account",
            label: "Sign out of GitHub".into(),
            shortcut: "",
            action: PaletteAction::SignOutGithub,
        });
    }
    actions.push(PaletteItem {
        section: "General",
        label: "Refresh".into(),
        shortcut: "R",
        action: PaletteAction::Refresh,
    });
    actions.push(PaletteItem {
        section: "General",
        label: "Keyboard shortcuts".into(),
        shortcut: "?",
        action: PaletteAction::ToggleHelp,
    });
    actions.push(PaletteItem {
        section: "General",
        label: "Quit sup".into(),
        shortcut: "⌘Q",
        action: PaletteAction::Quit,
    });

    let mut repos = Vec::new();
    let mut sorts = Vec::new();
    if !in_detail {
        for (i, r) in app.filter.repos.iter().enumerate() {
            repos.push(PaletteItem {
                section: "Repositories",
                label: r.clone(),
                shortcut: "",
                action: PaletteAction::JumpRepo(Some(i)),
            });
        }
        if app.filter.repo_filter_index.is_some() {
            repos.push(PaletteItem {
                section: "Repositories",
                label: "All repositories".into(),
                shortcut: "",
                action: PaletteAction::JumpRepo(None),
            });
        }
        for col in SortColumn::ALL {
            let mut label = format!("Sort by {}", col.name());
            if app.sort.by == col {
                label.push_str(" (reverse)");
            }
            sorts.push(PaletteItem {
                section: "Sort",
                label,
                shortcut: "",
                action: PaletteAction::SortBy(col),
            });
        }
    }

    let matches_q = |it: &PaletteItem| {
        q.is_empty()
            || format!("{} {}", it.label, it.section)
                .to_lowercase()
                .contains(&q)
    };

    let mut out = Vec::new();
    if !q.is_empty() {
        out.extend(repos.into_iter().filter(&matches_q));
        out.extend(actions.into_iter().filter(&matches_q));
        out.extend(sorts.into_iter().filter(&matches_q));
    } else {
        out.extend(actions.into_iter().filter(&matches_q));
        out.extend(sorts.into_iter().filter(&matches_q));
        out.extend(repos.into_iter().filter(&matches_q));
    }
    out
}

// ---------------------------------------------------------------------------
// Renderers (Cinder Peak native typography)
// ---------------------------------------------------------------------------

pub fn render_palette_modal(
    app: &SupApp,
    palette: &PaletteState,
    win_h: f32,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let items = build_palette_items(app, palette.input.as_str());
    let list_h = PALETTE_LIST_H.min(win_h - PALETTE_CHROME_H).max(120.0);

    let mut list_col = div()
        .id("palette-list")
        .flex()
        .flex_col()
        .w_full()
        .h(px(list_h))
        .py_1()
        .overflow_y_scroll()
        .track_scroll(&palette.scroll);
    if items.is_empty() {
        list_col = list_col.child(
            div()
                .px_4()
                .py_6()
                .flex()
                .justify_center()
                .text_sm()
                .text_color(current_theme().muted)
                .child(format!("No commands match \"{}\"", palette.input.as_str())),
        );
    } else {
        let mut last_section: Option<&str> = None;
        for (idx, it) in items.iter().enumerate() {
            let mut heading = None;
            if last_section != Some(it.section) {
                last_section = Some(it.section);
                heading = Some(
                    div()
                        .px_4()
                        .pt_2()
                        .pb_1()
                        .text_size(px(10.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(current_theme().faint)
                        .child(it.section.to_uppercase()),
                );
            }
            let selected = idx == palette.cursor;
            let action = it.action.clone();
            let is_active_choice = matches!(
                &it.action,
                PaletteAction::SelectMaterial(id) if *id == crate::theme::current_material().id
            ) || matches!(
                &it.action,
                PaletteAction::ToggleMatchIconTheme if crate::app_icon::match_theme_enabled()
            );
            let t = current_theme();
            // The heading goes in its first row's child, so child index == item index for scrolling
            let row = div()
                .id(("pal-item", idx))
                .relative()
                .cursor_pointer()
                .h(px(34.0))
                .mx(px(10.0))
                .px_3()
                .rounded(px(12.0))
                .flex()
                .items_center()
                .justify_between()
                .when(selected, |s| {
                    s.child(squircle_surface(
                        12.0,
                        t.row_selected_fill(),
                        TRANSPARENT,
                        Some(t.row_top_highlight()),
                    ))
                })
                .when(!selected, |s| s.bg(TRANSPARENT))
                .when(!selected, |s| s.hover(move |h| h.bg(t.row_hover_bg())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.palette = None;
                    this.run_palette_action(action.clone(), cx);
                }))
                .child(
                    div().flex().items_center().gap_2().child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if selected {
                                t.text_bright
                            } else {
                                t.text_secondary
                            })
                            .child(it.label.clone()),
                    ),
                )
                .when(is_active_choice, |s| {
                    s.child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(t.accent)
                            .child("Active"),
                    )
                })
                .when(!it.shortcut.is_empty(), |s| {
                    s.child(
                        div()
                            .relative()
                            .h(px(19.0))
                            .min_w(px(22.0))
                            .px(px(5.0))
                            .rounded(px(5.0))
                            .shadow(t.keycap_shadow())
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(squircle_surface(
                                5.0,
                                t.keycap_fill(),
                                t.keycap_border(),
                                None,
                            ))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .line_height(px(11.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(t.muted)
                                    .child(it.shortcut),
                            ),
                    )
                });
            list_col = list_col.child(div().flex_none().children(heading).child(row));
        }
    }

    let t_pal = current_theme();
    let card = div()
        .id("palette-card")
        .relative()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .w(px(580.0))
        .rounded(px(22.0))
        .shadow(modal_shadow())
        .flex()
        .flex_col()
        .child(squircle_surface(
            22.0,
            t_pal.modal_surface,
            t_pal.border_strong,
            Some(t_pal.pane_top_highlight()),
        ))
        .child(
            div()
                .pl_5()
                .pr_4()
                .pt_3p5()
                .pb_2p5()
                .cursor(gpui::CursorStyle::IBeam)
                .flex()
                .items_center()
                .gap_2()
                .child(text_field(
                    InputId::Palette,
                    &palette.input,
                    "Search commands, repositories, or sort…",
                    FieldStyle::size(14.0),
                    true,
                    cx,
                ))
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(t_pal.faint)
                        .child(format!("{} commands", items.len())),
                ),
        )
        .child(list_col)
        .child({
            let t = current_theme();
            let fhint = |desc: &'static str, k: &'static str| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .line_height(px(14.0))
                            .text_color(t.faint)
                            .child(desc),
                    )
                    .child(
                        div()
                            .h(px(17.0))
                            .min_w(px(17.0))
                            .px(px(4.5))
                            .rounded(px(4.5))
                            .bg(t.keycap_fill())
                            .border_1()
                            .border_color(t.keycap_border())
                            .shadow(t.keycap_shadow())
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.0))
                            .line_height(px(11.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(t.muted)
                            .child(k),
                    )
            };
            div()
                .px_4()
                .pt_2()
                .pb_3()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_4()
                        .child(fhint("Select", "↑↓"))
                        .child(fhint("Run", "↩")),
                )
                .child(fhint("Close", "Esc"))
        });

    let animate = !crate::theme::is_screenshot_mode();
    let card_el: AnyElement = if animate {
        card.with_spring(
            "palette-card-spring",
            SpringAnimation::new(SpringConfig::new(420.0, 32.0, 1.0))
                .to(1.0_f32)
                .from(0.0_f32)
                .with_epsilon(0.005),
            |this, p| {
                let t = p.clamp(0.0, 1.0);
                this.mt(px(-10.0 * (1.0 - t))).opacity(t)
            },
        )
        .into_any_element()
    } else {
        card.into_any_element()
    };

    let backdrop = div()
        .id("palette-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .bg(current_theme().modal_backdrop())
        .flex()
        .justify_center()
        .items_start()
        .pt(px(88.0))
        .on_click(cx.listener(|this, _, _, cx| {
            this.palette = None;
            cx.notify();
        }))
        .child(card_el);

    if animate {
        backdrop
            .with_animation(
                "palette-backdrop-fade",
                Animation::new(Duration::from_millis(130)).with_easing(ease_out_quint()),
                |this, delta| this.opacity(delta),
            )
            .into_any_element()
    } else {
        backdrop.into_any_element()
    }
}

pub fn render_merge_modal(
    app: &SupApp,
    md: &MergeModalState,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let detail = app.detail_cache.get(&md.pr.key()).map(|d| d.as_ref());
    let (state_ok, state_text) = detail
        .map(merge_state)
        .unwrap_or((0, "Loading pull request status…"));
    let accent = match state_ok {
        1 => current_theme().green,
        -1 => current_theme().red,
        _ => current_theme().amber,
    };
    let methods = detail.map(allowed_merge_methods).unwrap_or_default();
    let selected_method = md.selected_method(detail);
    let block_reason = md.block_reason(detail);
    let can_admin =
        detail.is_some_and(|d| d.viewer_can_merge_as_admin && d.merge_state_status == "BLOCKED");
    let branch_name = detail
        .map(|d| d.head_ref_name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&md.pr.head_ref_name)
        .to_string();

    let mut body = div().flex().flex_col().gap_4().p_5();

    // Status row
    body = body.child(
        div()
            .relative()
            .px_3()
            .py_2p5()
            .rounded(px(10.0))
            .flex()
            .items_center()
            .gap_2p5()
            .child(squircle_surface(
                10.0,
                current_theme().bg,
                current_theme().border,
                None,
            ))
            .child(
                div()
                    .w(px(8.0))
                    .h(px(8.0))
                    .rounded_full()
                    .flex_none()
                    .bg(accent),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(current_theme().text)
                    .child(state_text),
            ),
    );

    if let Some(d) = detail
        && let Some(am) = &d.auto_merge_request
    {
        body = body.child(
            div()
                .text_xs()
                .text_color(current_theme().green_bright)
                .child(format!(
                    "Auto-merge is already enabled ({})",
                    am.merge_method.to_lowercase()
                )),
        );
    }

    // Method radio group
    if !methods.is_empty() {
        let mut mcol = div().flex().flex_col().gap_1p5();
        for mm in methods {
            let is_sel = selected_method.is_some_and(|s| s.id == mm.id);
            let id = mm.id;
            mcol = mcol.child(
                div()
                    .id(SharedString::from(format!("merge-method-{id}")))
                    .relative()
                    .cursor_pointer()
                    .px_3()
                    .py_2()
                    .rounded(px(10.0))
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(squircle_surface(
                        10.0,
                        if is_sel {
                            current_theme().row_selected
                        } else {
                            current_theme().bg
                        },
                        if is_sel {
                            current_theme().accent
                        } else {
                            current_theme().border
                        },
                        None,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(m) = this.merge_modal.as_mut() {
                            m.method = id.to_string();
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .w(px(14.0))
                            .h(px(14.0))
                            .rounded_full()
                            .border_1()
                            .border_color(if is_sel {
                                current_theme().accent
                            } else {
                                current_theme().border_strong
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(is_sel, |s| {
                                s.child(
                                    div()
                                        .w(px(7.0))
                                        .h(px(7.0))
                                        .rounded_full()
                                        .bg(current_theme().accent),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if is_sel {
                                current_theme().text_bright
                            } else {
                                current_theme().text_secondary
                            })
                            .child(mm.label),
                    ),
            );
        }
        body = body.child(mcol);
    }

    // Checkboxes
    let checkbox = |id: &'static str, checked: bool, label: String, shortcut: &'static str| {
        div()
            .id(id)
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_between()
            .py_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(
                        div()
                            .w(px(15.0))
                            .h(px(15.0))
                            .rounded_xs()
                            .bg(if checked {
                                current_theme().add_bg
                            } else {
                                current_theme().bg
                            })
                            .border_1()
                            .border_color(if checked {
                                current_theme().green
                            } else {
                                current_theme().border_strong
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.0))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(current_theme().green_bright)
                            .child(if checked { "✓" } else { "" }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(current_theme().text)
                            .child(label),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(crate::fonts::code_font_family())
                    .text_color(current_theme().faint)
                    .child(shortcut),
            )
    };

    let mut opts = div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            checkbox(
                "merge-opt-branch",
                md.delete_branch,
                format!("Delete branch {branch_name} after merge"),
                "b",
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(m) = this.merge_modal.as_mut() {
                    m.delete_branch = !m.delete_branch;
                    cx.notify();
                }
            })),
        )
        .child(
            checkbox("merge-opt-auto", md.auto, "Enable auto-merge".into(), "a").on_click(
                cx.listener(|this, _, _, cx| {
                    if let Some(m) = this.merge_modal.as_mut() {
                        m.auto = !m.auto;
                        if m.auto {
                            m.admin = false;
                        }
                        cx.notify();
                    }
                }),
            ),
        );

    if can_admin {
        opts = opts.child(
            checkbox(
                "merge-opt-admin",
                md.admin,
                "Bypass rules and merge as admin".into(),
                "!",
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(m) = this.merge_modal.as_mut() {
                    m.admin = !m.admin;
                    if m.admin {
                        m.auto = false;
                    }
                    cx.notify();
                }
            })),
        );
    }
    body = body.child(opts);

    let confirm_label = if md.auto {
        "Enable auto-merge"
    } else {
        "Merge pull request"
    };

    let footer = if let Some(reason) = block_reason {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .text_xs()
                    .text_color(current_theme().red_bright)
                    .child(reason),
            )
            .child(
                div()
                    .id("merge-cancel-blocked")
                    .relative()
                    .cursor_pointer()
                    .h(px(30.0))
                    .px_4()
                    .rounded(px(15.0))
                    .shadow(current_theme().pill_shadow())
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(current_theme().text_secondary)
                    .child(squircle_surface(
                        15.0,
                        current_theme().control_bg(),
                        current_theme().border,
                        None,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.merge_modal = None;
                        cx.notify();
                    }))
                    .child("Close"),
            )
    } else {
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_xs()
                    .text_color(current_theme().faint)
                    .child("↑↓ method · Enter / y confirm"),
            )
            .child({
                let t = current_theme();
                let green_pill = t.glass_green_pill();
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("merge-cancel")
                            .cursor_pointer()
                            .h(px(30.0))
                            .px_4()
                            .rounded_full()
                            .bg(t.control_bg())
                            .border_1()
                            .border_color(t.border)
                            .shadow(t.pill_shadow())
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(t.text_secondary)
                            .hover(move |s| s.bg(t.surface_hover).text_color(t.text_bright))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.merge_modal = None;
                                cx.notify();
                            }))
                            .child("Cancel"),
                    )
                    .child(
                        div()
                            .id("merge-confirm")
                            .cursor_pointer()
                            .h(px(30.0))
                            .px_4()
                            .rounded_full()
                            .bg(green_pill.fill)
                            .border_1()
                            .border_color(green_pill.border)
                            .shadow(green_pill.shadow)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(green_pill.fg)
                            .hover(move |s| s.bg(green_pill.hover_fill))
                            .active(|s| s.opacity(0.85))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_merge(cx);
                            }))
                            .child(confirm_label),
                    )
            })
    };

    let t = current_theme();
    let animate = !crate::theme::is_screenshot_mode();
    let card = div()
        .id("merge-card")
        .relative()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .w(px(500.0))
        .rounded(px(22.0))
        .shadow(modal_shadow())
        .flex()
        .flex_col()
        .child(squircle_surface(
            22.0,
            t.modal_surface,
            t.border_strong,
            Some(t.pane_top_highlight()),
        ))
        .child(
            div()
                .px_6()
                .pt_5()
                .pb_1()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(15.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.text_bright)
                        .child(format!("Merge PR #{}", md.pr.number)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(t.muted)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(format!("{} · {}", md.pr.title, md.pr.slug())),
                ),
        )
        .child(body)
        .child(div().px_6().pt_1().pb_5().child(footer));

    div()
        .id("merge-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .bg(t.modal_backdrop())
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(|this, _, _, cx| {
            this.merge_modal = None;
            cx.notify();
        }))
        .child(if animate {
            card.with_spring(
                "merge-modal-pop",
                SpringAnimation::new(SpringConfig::new(460.0, 32.0, 1.0))
                    .to(1.0_f32)
                    .from(0.0_f32)
                    .with_epsilon(0.005),
                |this, p| {
                    let prog = p.clamp(0.0, 1.0);
                    this.mt(px((1.0 - prog) * 10.0)).opacity(prog)
                },
            )
            .into_any_element()
        } else {
            card.into_any_element()
        })
        .into_any_element()
}

pub fn render_confirm_modal(cm: &ConfirmModalState, cx: &mut Context<SupApp>) -> AnyElement {
    let t = current_theme();
    let pill = match cm.action.as_str() {
        "approve" => t.glass_green_pill(),
        "close" => t.glass_red_pill(),
        _ => t.glass_amber_pill(),
    };
    let animate = !crate::theme::is_screenshot_mode();

    let card = div()
        .id("confirm-card")
        .relative()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .w(px(416.0))
        .rounded(px(22.0))
        .shadow(modal_shadow())
        .flex()
        .flex_col()
        .child(squircle_surface(
            22.0,
            t.modal_surface,
            t.border_strong,
            Some(t.pane_top_highlight()),
        ))
        .child(
            div()
                .px_6()
                .pt_6()
                .pb_5()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(16.0))
                        .line_height(px(21.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.text_bright)
                        .child(cm.title()),
                )
                .child(
                    div()
                        .text_size(px(13.5))
                        .line_height(px(19.0))
                        .text_color(t.text)
                        .child(cm.pr.title.clone()),
                )
                .child(div().text_xs().text_color(t.muted).child(format!(
                    "{} · {}",
                    cm.pr.slug(),
                    cm.pr.author_login()
                )))
                .child(
                    div()
                        .mt_4()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .child(
                            div()
                                .id("confirm-cancel")
                                .cursor_pointer()
                                .h(px(30.0))
                                .px_4()
                                .rounded_full()
                                .bg(t.control_bg())
                                .border_1()
                                .border_color(t.border)
                                .shadow(t.pill_shadow())
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .hover(move |s| s.bg(t.surface_hover).text_color(t.text_bright))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirm_modal = None;
                                    cx.notify();
                                }))
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id("confirm-ok")
                                .cursor_pointer()
                                .h(px(30.0))
                                .px_4()
                                .rounded_full()
                                .bg(pill.fill)
                                .border_1()
                                .border_color(pill.border)
                                .shadow(pill.shadow)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(pill.fg)
                                .hover(move |s| s.bg(pill.hover_fill))
                                .active(|s| s.opacity(0.85))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.execute_confirm(cx);
                                }))
                                .child(cm.button_label()),
                        ),
                ),
        );

    div()
        .id("confirm-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .bg(t.modal_backdrop())
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(|this, _, _, cx| {
            this.confirm_modal = None;
            cx.notify();
        }))
        .child(if animate {
            card.with_spring(
                "confirm-modal-pop",
                SpringAnimation::new(SpringConfig::new(460.0, 32.0, 1.0))
                    .to(1.0_f32)
                    .from(0.0_f32)
                    .with_epsilon(0.005),
                |this, p| {
                    let prog = p.clamp(0.0, 1.0);
                    this.mt(px((1.0 - prog) * 10.0)).opacity(prog)
                },
            )
            .into_any_element()
        } else {
            card.into_any_element()
        })
        .into_any_element()
}

pub fn render_comment_modal(cd: &CommentModalState, cx: &mut Context<SupApp>) -> AnyElement {
    let is_rc = cd.action == "request-changes";
    let title = if is_rc {
        format!("Request changes on PR #{}", cd.pr.number)
    } else {
        format!("Comment on PR #{}", cd.pr.number)
    };
    let submit_label = if is_rc {
        "Request changes"
    } else {
        "Post comment"
    };

    let mut mentions_el = div();
    if !cd.matches.is_empty() {
        let mut mcol = div()
            .mt_2()
            .rounded_md()
            .bg(current_theme().bg)
            .border_1()
            .border_color(current_theme().border)
            .overflow_hidden();
        for (i, c) in cd.matches.iter().enumerate() {
            let sel = i == cd.pick;
            mcol = mcol.child(
                div()
                    .id(("mention", i))
                    .cursor_pointer()
                    .px_3()
                    .py_1p5()
                    .bg(if sel {
                        current_theme().row_selected
                    } else {
                        current_theme().bg
                    })
                    .flex()
                    .items_center()
                    .gap_2()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(m) = this.comment_modal.as_mut() {
                            m.pick = i;
                            m.accept_mention();
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(if sel {
                                current_theme().accent
                            } else {
                                current_theme().text_bright
                            })
                            .child(format!("@{}", c.id)),
                    )
                    .when(!c.name.is_empty(), |s| {
                        s.child(
                            div()
                                .text_xs()
                                .text_color(current_theme().muted)
                                .child(c.name.clone()),
                        )
                    }),
            );
        }
        mentions_el = mcol;
    }

    let t = current_theme();
    let pill = if is_rc {
        t.glass_red_pill()
    } else {
        t.glass_green_pill()
    };
    let animate = !crate::theme::is_screenshot_mode();

    let card = div()
        .id("comment-card")
        .relative()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .w(px(560.0))
        .rounded(px(22.0))
        .shadow(modal_shadow())
        .flex()
        .flex_col()
        .child(squircle_surface(
            22.0,
            t.modal_surface,
            t.border_strong,
            Some(t.pane_top_highlight()),
        ))
        .child(
            div()
                .px_6()
                .pt_5()
                .pb_3()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_size(px(15.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.text_bright)
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(t.muted)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(cd.pr.title.clone()),
                ),
        )
        .child(
            div()
                .px_6()
                .pb_4()
                .flex()
                .flex_col()
                .child(
                    div()
                        .relative()
                        .h(px(184.0))
                        .rounded(px(12.0))
                        .cursor(gpui::CursorStyle::IBeam)
                        .child(squircle_surface(12.0, t.chrome_surface(), t.border, None))
                        .child(text_field(
                            InputId::Comment,
                            &cd.input,
                            "Write a comment… type @ to mention someone",
                            FieldStyle::padded(13.0, 14.0, 12.0),
                            true,
                            cx,
                        )),
                )
                .child(mentions_el),
        )
        .child(
            div()
                .px_6()
                .pb_5()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(div().text_size(px(11.5)).text_color(t.faint).child("Send"))
                        .child(
                            div()
                                .relative()
                                .h(px(17.0))
                                .px(px(5.0))
                                .rounded(px(5.0))
                                .shadow(t.keycap_shadow())
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(squircle_surface(
                                    5.0,
                                    t.keycap_fill(),
                                    t.keycap_border(),
                                    None,
                                ))
                                .child(div().text_size(px(10.0)).text_color(t.muted).child("⌘↩")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("comment-cancel")
                                .cursor_pointer()
                                .h(px(30.0))
                                .px_4()
                                .rounded_full()
                                .bg(t.control_bg())
                                .border_1()
                                .border_color(t.border)
                                .shadow(t.pill_shadow())
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .hover(move |s| s.bg(t.surface_hover).text_color(t.text_bright))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dismiss_comment_saving_draft(cx);
                                }))
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id("comment-send")
                                .cursor_pointer()
                                .h(px(30.0))
                                .px_4()
                                .rounded_full()
                                .bg(pill.fill)
                                .border_1()
                                .border_color(pill.border)
                                .shadow(pill.shadow)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(pill.fg)
                                .hover(move |s| s.bg(pill.hover_fill))
                                .active(|s| s.opacity(0.85))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.submit_comment_modal(cx);
                                }))
                                .child(submit_label),
                        ),
                ),
        );

    div()
        .id("comment-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .bg(t.modal_backdrop())
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(|this, _, _, cx| {
            this.dismiss_comment_saving_draft(cx);
        }))
        .child(if animate {
            card.with_spring(
                "comment-modal-pop",
                SpringAnimation::new(SpringConfig::new(460.0, 32.0, 1.0))
                    .to(1.0_f32)
                    .from(0.0_f32)
                    .with_epsilon(0.005),
                |this, p| {
                    let prog = p.clamp(0.0, 1.0);
                    this.mt(px((1.0 - prog) * 10.0)).opacity(prog)
                },
            )
            .into_any_element()
        } else {
            card.into_any_element()
        })
        .into_any_element()
}

pub fn render_picker_modal(
    app: &SupApp,
    p: &PickerModalState,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let vis = p.visible();
    let max_rows = 10usize;
    let start = if p.cursor >= max_rows {
        p.cursor - max_rows + 1
    } else {
        0
    };
    let end = (start + max_rows).min(vis.len());
    let labels = p.kind == PickerKind::Labels;
    let (latest, _) = app
        .detail_cache
        .get(&p.pr.key())
        .filter(|_| !labels)
        .map(|d| latest_review_states(d))
        .unwrap_or_default();

    // One height, so loading and filtering don't move the card.
    let mut list_col = div()
        .flex()
        .flex_col()
        .h(px(max_rows as f32 * 34.0 + 8.0))
        .py_1();
    if p.loading {
        list_col = list_col.child(
            div()
                .px_4()
                .py_6()
                .text_sm()
                .text_color(current_theme().amber)
                .child(if labels {
                    "Loading labels…"
                } else {
                    "Loading people…"
                }),
        );
    } else if let Some(err) = p.err.as_ref().filter(|_| p.cands.is_empty()) {
        list_col = list_col.child(
            div()
                .px_4()
                .py_6()
                .text_sm()
                .text_color(current_theme().red_bright)
                .child(err.clone()),
        );
    } else if vis.is_empty() {
        list_col = list_col.child(
            div()
                .px_4()
                .py_6()
                .text_sm()
                .text_color(current_theme().muted)
                .child("No matches."),
        );
    } else {
        for (idx, c) in vis.iter().enumerate().take(end).skip(start) {
            let is_cur = idx == p.cursor;
            let checked = p.selected.contains(&c.id);
            let cid = c.id.clone();
            let rev_tag = latest.get(&c.id).map(|s| match s.as_str() {
                "APPROVED" => ("Approved", current_theme().green_bright),
                "CHANGES_REQUESTED" => ("Changes", current_theme().red_bright),
                _ => ("Commented", current_theme().cyan),
            });
            list_col = list_col.child(
                div()
                    .id(("pick-row", idx))
                    .relative()
                    .cursor_pointer()
                    .h(px(34.0))
                    .px_4()
                    .bg(if is_cur {
                        current_theme().row_selected
                    } else {
                        current_theme().surface
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(pk) = this.picker_modal.as_mut() {
                            pk.cursor = idx;
                            if !pk.selected.remove(&cid) {
                                pk.selected.insert(cid.clone());
                            }
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .min_w_0()
                            .gap_2p5()
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(15.0))
                                    .h(px(15.0))
                                    .rounded_xs()
                                    .bg(if checked {
                                        current_theme().add_bg
                                    } else {
                                        current_theme().bg
                                    })
                                    .border_1()
                                    .border_color(if checked {
                                        current_theme().green
                                    } else {
                                        current_theme().border_strong
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(10.0))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(current_theme().green_bright)
                                    .child(if checked { "✓" } else { "" }),
                            )
                            .when_some(p.colors.get(&c.id), |s, color| {
                                s.child(
                                    div()
                                        .flex_none()
                                        .size(px(8.0))
                                        .rounded_full()
                                        .bg(label_colors(color).1),
                                )
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(if is_cur {
                                        current_theme().text_bright
                                    } else {
                                        current_theme().text_secondary
                                    })
                                    .child(c.id.clone()),
                            )
                            .when(!c.name.is_empty(), |s| {
                                s.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(current_theme().muted)
                                        .child(c.name.clone()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when_some(rev_tag, |s, (lbl, col)| {
                                s.child(div().text_xs().text_color(col).child(lbl))
                            })
                            .when(c.suggested, |s| {
                                s.child(
                                    div()
                                        .text_xs()
                                        .text_color(current_theme().amber)
                                        .child("Suggested"),
                                )
                            })
                            .when(c.team, |s| {
                                s.child(
                                    div()
                                        .text_xs()
                                        .text_color(current_theme().purple)
                                        .child("Team"),
                                )
                            }),
                    ),
            );
        }
    }

    let (add, remove) = p.changes();
    let t = current_theme();
    let green_pill = t.glass_green_pill();
    let animate = !crate::theme::is_screenshot_mode();

    let card = div()
        .id("picker-card")
        .relative()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .w(px(520.0))
        .rounded(px(22.0))
        .shadow(modal_shadow())
        .flex()
        .flex_col()
        .child(squircle_surface(
            22.0,
            t.modal_surface,
            t.border_strong,
            Some(t.pane_top_highlight()),
        ))
        .child(
            div()
                .px_5()
                .pt_4()
                .pb_2()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.text_bright)
                        .child(if labels {
                            "Labels"
                        } else {
                            "Request reviewers"
                        }),
                )
                .when(p.stale, |s| {
                    s.child(div().text_xs().text_color(t.muted).child("Updating…"))
                }),
        )
        .child(
            div()
                .relative()
                .mx_4()
                .mb_2()
                .px_3p5()
                .h(px(34.0))
                .rounded(px(17.0))
                .cursor(gpui::CursorStyle::IBeam)
                .flex()
                .items_center()
                .child(squircle_surface(17.0, t.chrome_surface(), t.border, None))
                .child(text_field(
                    InputId::Picker,
                    &p.input,
                    if labels {
                        "Filter labels…"
                    } else {
                        "Filter people or teams…"
                    },
                    FieldStyle::size(13.0),
                    true,
                    cx,
                )),
        )
        .child(list_col)
        .child(
            div()
                .px_5()
                .pt_3()
                .pb_4()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .when(!add.is_empty(), |s| {
                            s.child(
                                div()
                                    .text_color(t.green_bright)
                                    .child(format!("+ {}", add.join(", "))),
                            )
                        })
                        .when(!remove.is_empty(), |s| {
                            s.child(
                                div()
                                    .text_color(t.red_bright)
                                    .child(format!("− {}", remove.join(", "))),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("picker-cancel")
                                .cursor_pointer()
                                .h(px(30.0))
                                .px_4()
                                .rounded_full()
                                .bg(t.control_bg())
                                .border_1()
                                .border_color(t.border)
                                .shadow(t.pill_shadow())
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .hover(move |s| s.bg(t.surface_hover).text_color(t.text_bright))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.picker_modal = None;
                                    cx.notify();
                                }))
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id("picker-save")
                                .cursor_pointer()
                                .h(px(30.0))
                                .px_4()
                                .rounded_full()
                                .bg(green_pill.fill)
                                .border_1()
                                .border_color(green_pill.border)
                                .shadow(green_pill.shadow)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(green_pill.fg)
                                .hover(move |s| s.bg(green_pill.hover_fill))
                                .active(|s| s.opacity(0.85))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.save_picker_modal(cx);
                                }))
                                .child("Save"),
                        ),
                ),
        );

    div()
        .id("picker-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .bg(t.modal_backdrop())
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(|this, _, _, cx| {
            this.picker_modal = None;
            cx.notify();
        }))
        .child(if animate {
            card.with_spring(
                "picker-modal-pop",
                SpringAnimation::new(SpringConfig::new(460.0, 32.0, 1.0))
                    .to(1.0_f32)
                    .from(0.0_f32)
                    .with_epsilon(0.005),
                |this, p| {
                    let prog = p.clamp(0.0, 1.0);
                    this.mt(px((1.0 - prog) * 10.0)).opacity(prog)
                },
            )
            .into_any_element()
        } else {
            card.into_any_element()
        })
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Theme Picker Modal (all 34 Dark + Light themes with live preview swatches)
// ---------------------------------------------------------------------------

pub fn render_theme_modal(app: &SupApp, cx: &mut Context<SupApp>) -> AnyElement {
    let Some(tm) = &app.theme_modal else {
        return div().into_any_element();
    };
    let t = current_theme();
    let list = tm.filtered();
    let cur_cursor = tm.cursor.min(list.len().saturating_sub(1));

    let max_vis = 14usize;
    let start = if cur_cursor >= max_vis {
        cur_cursor + 1 - max_vis
    } else {
        0
    };
    let end = (start + max_vis).min(list.len());

    let mut rows_col = div().flex().flex_col().py_1().min_h(px(320.0));
    let mut last_dark: Option<bool> = None;

    if list.is_empty() {
        rows_col = rows_col.child(
            div()
                .px_4()
                .py_6()
                .text_xs()
                .text_color(t.muted)
                .child("No matching themes"),
        );
    } else {
        for (i, spec) in list.iter().enumerate().skip(start).take(end - start) {
            if last_dark != Some(spec.is_dark) {
                last_dark = Some(spec.is_dark);
                let heading = if spec.is_dark {
                    "DARK MODE (21)"
                } else {
                    "LIGHT MODE (13)"
                };
                rows_col = rows_col.child(
                    div()
                        .px_4()
                        .pt_2()
                        .pb_1()
                        .text_size(px(10.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.faint)
                        .child(heading),
                );
            }
            let selected = i == cur_cursor;
            let theme_id = spec.id;

            let mut swatch = div()
                .relative()
                .px_1p5()
                .py_1()
                .rounded(px(6.0))
                .flex()
                .items_center()
                .gap_1()
                .child(squircle_surface(
                    6.0,
                    hex(spec.bg),
                    if selected { hex(spec.accent) } else { t.border },
                    None,
                ));
            for dot in spec.swatch_dots() {
                swatch = swatch.child(
                    div()
                        .relative()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded_full()
                        .bg(dot),
                );
            }

            rows_col = rows_col.child(
                div()
                    .id(SharedString::from(format!("theme-row-{i}")))
                    .relative()
                    .cursor_pointer()
                    .mx(px(10.0))
                    .px_3()
                    .h(px(32.0))
                    .rounded(px(12.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .when(selected, |s| {
                        s.child(squircle_surface(
                            12.0,
                            t.row_selected_fill(),
                            t.row_selected_border(),
                            Some(t.row_top_highlight()),
                        ))
                    })
                    .when(!selected, |s| s.bg(TRANSPARENT))
                    .when(!selected, |s| s.hover(move |h| h.bg(t.row_hover_bg())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_theme(theme_id, true, cx);
                    }))
                    .child(
                        div()
                            .relative()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if selected {
                                t.text_bright
                            } else {
                                t.text_secondary
                            })
                            .child(spec.name),
                    )
                    .child(swatch),
            );
        }
    }

    let search_focused = tm.search_focused;
    let search_row_body: AnyElement = if search_focused {
        text_field(
            InputId::Theme,
            &tm.input,
            "Filter themes (dark, light, name)…",
            FieldStyle::size(14.0),
            true,
            cx,
        )
    } else if !tm.input.is_empty() {
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_size(px(14.0))
            .text_color(t.text_bright)
            .child(tm.input.text.clone())
            .into_any_element()
    } else {
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_size(px(14.0))
            .text_color(t.faint)
            .child("Press / to filter themes…")
            .into_any_element()
    };

    let is_glass = crate::theme::current_material().is_glass();
    let glass_modal_bg = if is_glass {
        with_alpha(t.modal_surface, if t.is_dark { 0.90 } else { 0.92 })
    } else {
        t.modal_surface
    };

    let card = div()
        .id("theme-modal-card")
        .relative()
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if let Some(tm) = this.theme_modal.as_mut()
                    && tm.search_focused
                {
                    tm.search_focused = false;
                    cx.notify();
                }
            }),
        )
        .on_click(|_, _, cx| cx.stop_propagation())
        .w(px(460.0))
        .rounded(px(22.0))
        .shadow(modal_shadow())
        .flex()
        .flex_col()
        .child(squircle_fill(
            22.0,
            glass_modal_bg,
            if is_glass { t.pane_top_sheen() } else { None },
        ))
        .child(
            div()
                .relative()
                .m(px(2.0))
                .rounded(px(20.0))
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("theme-search-row")
                        .pl_5()
                        .pr_4()
                        .pt_3p5()
                        .pb_2()
                        .cursor(if search_focused {
                            gpui::CursorStyle::IBeam
                        } else {
                            gpui::CursorStyle::PointingHand
                        })
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(tm) = this.theme_modal.as_mut()
                                    && !tm.search_focused
                                {
                                    tm.search_focused = true;
                                    tm.input.move_to_end();
                                    cx.notify();
                                }
                            }),
                        )
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(search_row_body)
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when(!search_focused, |s| {
                                    s.child(
                                        div()
                                            .relative()
                                            .h(px(18.0))
                                            .min_w(px(18.0))
                                            .px(px(5.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(10.5))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(t.muted)
                                            .child(squircle_surface(
                                                5.0,
                                                t.keycap_fill(),
                                                t.keycap_border(),
                                                None,
                                            ))
                                            .child("/"),
                                    )
                                })
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(t.faint)
                                        .child(format!("{}/34", list.len())),
                                ),
                        ),
                )
                .child(rows_col)
                .child(
                    div()
                        .px_4()
                        .pt_2()
                        .pb_3()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(11.0))
                        .text_color(t.faint)
                        .child(if search_focused {
                            "↑/↓ preview · ↩ apply · Esc done searching"
                        } else {
                            "j/k · ↑/↓ preview · / search · ↩ apply · Esc revert"
                        })
                        .child(div().text_color(t.muted).child(t.name)),
                ),
        )
        .child(squircle_border(
            22.0,
            if is_glass {
                Some(t.pane_outer_groove())
            } else {
                None
            },
            if is_glass {
                t.pane_border()
            } else {
                t.border_strong
            },
            Some(t.pane_top_highlight()),
        ));

    let animate = !crate::theme::is_screenshot_mode();
    let card_el: AnyElement = if animate {
        card.with_spring(
            "theme-card-spring",
            SpringAnimation::new(SpringConfig::new(420.0, 32.0, 1.0))
                .to(1.0_f32)
                .from(0.0_f32)
                .with_epsilon(0.005),
            |this, p| {
                let prog = p.clamp(0.0, 1.0);
                this.mt(px(-10.0 * (1.0 - prog))).opacity(prog)
            },
        )
        .into_any_element()
    } else {
        card.into_any_element()
    };

    div()
        .id("theme-modal-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .bg(t.modal_backdrop())
        .flex()
        .items_start()
        .justify_center()
        .pt(px(84.0))
        .on_click(cx.listener(|this, _, _, cx| {
            this.cancel_theme_modal(cx);
        }))
        .child(card_el)
        .into_any_element()
}

pub fn render_font_modal(app: &SupApp, cx: &mut Context<SupApp>) -> AnyElement {
    let Some(fm) = &app.font_modal else {
        return div().into_any_element();
    };
    let t = current_theme();
    let target = fm.target;
    let total_count = fm.active_options().len();
    let list = fm.filtered();
    let cur_cursor = fm.cursor.min(list.len().saturating_sub(1));

    let max_vis = 12usize;
    let start = if cur_cursor >= max_vis {
        cur_cursor + 1 - max_vis
    } else {
        0
    };
    let end = (start + max_vis).min(list.len());

    let mut rows_col = div().flex().flex_col().py_1().min_h(px(300.0));
    let mut last_rec: Option<bool> = None;

    if list.is_empty() {
        rows_col = rows_col.child(
            div()
                .px_4()
                .py_6()
                .text_xs()
                .text_color(t.muted)
                .child("No matching fonts installed"),
        );
    } else {
        let sample = match target {
            FontTarget::Code => "fn diff() +42 -7",
            FontTarget::Ui => "Palette IM · #1289",
        };
        for (i, opt) in list.iter().enumerate().skip(start).take(end - start) {
            if last_rec != Some(opt.is_recommended) {
                last_rec = Some(opt.is_recommended);
                let heading = if opt.is_recommended {
                    "RECOMMENDED"
                } else {
                    "ALL INSTALLED FONTS"
                };
                rows_col = rows_col.child(
                    div()
                        .px_4()
                        .pt_2()
                        .pb_1()
                        .text_size(px(10.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.faint)
                        .child(heading),
                );
            }
            let selected = i == cur_cursor;
            let opt_id = opt.id.clone();
            let opt_family = opt.family.clone();

            rows_col = rows_col.child(
                div()
                    .id(SharedString::from(format!("font-row-{i}")))
                    .relative()
                    .cursor_pointer()
                    .mx(px(10.0))
                    .px_3()
                    .h(px(34.0))
                    .rounded(px(12.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .when(selected, |s| {
                        s.child(squircle_surface(
                            12.0,
                            t.row_selected_fill(),
                            t.row_selected_border(),
                            Some(t.row_top_highlight()),
                        ))
                    })
                    .when(!selected, |s| s.bg(TRANSPARENT))
                    .when(!selected, |s| s.hover(move |h| h.bg(t.row_hover_bg())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_font_selection(target, &opt_id, true, cx);
                    }))
                    .child(
                        div()
                            .relative()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if selected {
                                t.text_bright
                            } else {
                                t.text_secondary
                            })
                            .child(opt.name.clone()),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .text_size(px(11.5))
                            .font_family(opt_family)
                            .text_color(if selected { t.text_secondary } else { t.muted })
                            .child(sample),
                    ),
            );
        }
    }

    let search_focused = fm.search_focused;
    let search_row_body: AnyElement = if search_focused {
        text_field(
            InputId::Font,
            &fm.input,
            "Filter installed fonts…",
            FieldStyle::size(13.5),
            true,
            cx,
        )
    } else if !fm.input.is_empty() {
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_size(px(13.5))
            .text_color(t.text_bright)
            .child(fm.input.text.clone())
            .into_any_element()
    } else {
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_size(px(13.5))
            .text_color(t.faint)
            .child("Press / to filter installed fonts…")
            .into_any_element()
    };

    let seg_btn = |id: &'static str, label: &'static str, tgt: FontTarget| {
        let active = target == tgt;
        div()
            .id(id)
            .relative()
            .cursor_pointer()
            .h(px(24.0))
            .px_3()
            .rounded(px(10.0))
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(if active { t.text_bright } else { t.muted })
            .when(active, |s| {
                s.child(squircle_surface(
                    10.0,
                    t.row_selected_fill(),
                    t.row_selected_border(),
                    Some(t.row_top_highlight()),
                ))
            })
            .when(!active, |s| {
                s.hover(move |h| h.text_color(t.text_secondary))
            })
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.switch_font_modal_target(tgt, cx);
            }))
            .child(div().relative().child(label))
    };

    let target_picker = div()
        .relative()
        .p(px(2.5))
        .rounded(px(12.5))
        .flex()
        .items_center()
        .gap_0p5()
        .child(squircle_surface(12.5, t.chrome_surface(), t.border, None))
        .child(seg_btn("font-tab-code", "Code", FontTarget::Code))
        .child(seg_btn("font-tab-ui", "Interface", FontTarget::Ui));

    let is_glass = crate::theme::current_material().is_glass();
    let glass_modal_bg = if is_glass {
        with_alpha(t.modal_surface, if t.is_dark { 0.90 } else { 0.92 })
    } else {
        t.modal_surface
    };

    let active_label = match target {
        FontTarget::Code => crate::fonts::current_code_font_name(),
        FontTarget::Ui => crate::fonts::current_ui_font_name(),
    };

    let card = div()
        .id("font-modal-card")
        .relative()
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if let Some(fm) = this.font_modal.as_mut()
                    && fm.search_focused
                {
                    fm.search_focused = false;
                    cx.notify();
                }
            }),
        )
        .on_click(|_, _, cx| cx.stop_propagation())
        .w(px(500.0))
        .rounded(px(22.0))
        .shadow(modal_shadow())
        .flex()
        .flex_col()
        .child(squircle_fill(
            22.0,
            glass_modal_bg,
            if is_glass { t.pane_top_sheen() } else { None },
        ))
        .child(
            div()
                .relative()
                .m(px(2.0))
                .rounded(px(20.0))
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .pl_5()
                        .pr_4()
                        .pt_3p5()
                        .pb_2()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(t.text_bright)
                                .child("Fonts"),
                        )
                        .child(target_picker),
                )
                .child(
                    div()
                        .id("font-search-row")
                        .pl_5()
                        .pr_4()
                        .pt_1()
                        .pb_2()
                        .cursor(if search_focused {
                            gpui::CursorStyle::IBeam
                        } else {
                            gpui::CursorStyle::PointingHand
                        })
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(fm) = this.font_modal.as_mut()
                                    && !fm.search_focused
                                {
                                    fm.search_focused = true;
                                    fm.input.move_to_end();
                                    cx.notify();
                                }
                            }),
                        )
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(search_row_body)
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when(!search_focused, |d| {
                                    d.child(
                                        div()
                                            .relative()
                                            .h(px(18.0))
                                            .px(px(5.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(10.5))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(t.muted)
                                            .child(squircle_surface(
                                                5.0,
                                                t.keycap_fill(),
                                                t.keycap_border(),
                                                None,
                                            ))
                                            .child("/"),
                                    )
                                })
                                .child(div().text_xs().text_color(t.faint).child(format!(
                                    "{}/{}",
                                    list.len(),
                                    total_count
                                ))),
                        ),
                )
                .child(rows_col)
                .child(
                    div()
                        .px_4()
                        .pt_2()
                        .pb_3()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(11.0))
                        .text_color(t.faint)
                        .child(if search_focused {
                            "↑/↓ preview · ↩ apply · Esc done searching"
                        } else {
                            "j/k preview · Tab switch · / search · ↩ apply · Esc revert"
                        })
                        .child(div().text_color(t.muted).child(active_label)),
                ),
        )
        .child(squircle_border(
            22.0,
            if is_glass {
                Some(t.pane_outer_groove())
            } else {
                None
            },
            if is_glass {
                t.pane_border()
            } else {
                t.border_strong
            },
            Some(t.pane_top_highlight()),
        ));

    let animate = !crate::theme::is_screenshot_mode();
    let card_el: AnyElement = if animate {
        card.with_spring(
            "font-card-spring",
            SpringAnimation::new(SpringConfig::new(420.0, 32.0, 1.0))
                .to(1.0_f32)
                .from(0.0_f32)
                .with_epsilon(0.005),
            |this, p| {
                let prog = p.clamp(0.0, 1.0);
                this.mt(px(-10.0 * (1.0 - prog))).opacity(prog)
            },
        )
        .into_any_element()
    } else {
        card.into_any_element()
    };

    div()
        .id("font-modal-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .bg(t.modal_backdrop())
        .flex()
        .items_start()
        .justify_center()
        .pt(px(84.0))
        .on_click(cx.listener(|this, _, _, cx| {
            this.cancel_font_modal(cx);
        }))
        .child(card_el)
        .into_any_element()
}

pub fn render_feedback_modal(
    app: &SupApp,
    fm: &FeedbackModalState,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let t = current_theme();
    let animate = !crate::theme::is_screenshot_mode();
    let pill = t.glass_green_pill();
    let title_focused = fm.focus == FeedbackFocus::Title;
    let details_focused = fm.focus == FeedbackFocus::Details;
    let starred = app.sup_starred;
    let is_light = (0.2126 * t.bg.r + 0.7152 * t.bg.g + 0.0722 * t.bg.b) > 0.5;
    let star_samples = active_star_samples(
        &app.star_bursts,
        StarBurstOrigin::FeedbackModal,
        std::time::Instant::now(),
    );
    let star_shimmer = star_pill_shimmer(14.0, is_light, &star_samples);

    let mut cat_row = div().flex().items_center().gap_1p5();
    for cat in FeedbackCategory::ALL {
        let active = fm.category == cat;
        let grp = SharedString::from(format!("fb-cat-grp-{}", cat.label()));
        cat_row = cat_row.child(
            div()
                .id(SharedString::from(format!("fb-cat-{}", cat.label())))
                .group(grp.clone())
                .relative()
                .cursor_pointer()
                .h(px(26.0))
                .px_3()
                .rounded(px(8.5))
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if active { t.text_bright } else { t.muted })
                .when(active, |s| {
                    s.shadow(t.pill_shadow()).child(squircle_surface(
                        13.0,
                        t.pill_active_bg(),
                        t.border_strong,
                        None,
                    ))
                })
                .when(!active, |s| {
                    s.child(squircle_surface(13.0, t.chrome_surface(), t.border, None))
                        .child(squircle_hover_fill(grp, 13.0, t.surface_hover))
                        .hover(move |h| h.text_color(t.text_bright))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(m) = this.feedback_modal.as_mut() {
                        m.category = cat;
                        cx.notify();
                    }
                }))
                .child(cat.label()),
        );
    }

    let star_hover_bg = if starred { t.amber_bg } else { t.surface_hover };
    let star_btn = div()
        .id("fb-star-sup-btn")
        .group("fb-star-sup-grp")
        .relative()
        .cursor_pointer()
        .h(px(28.0))
        .px_3()
        .rounded(px(9.0))
        .shadow(t.pill_shadow())
        .flex()
        .items_center()
        .gap_1p5()
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(if starred { t.amber } else { t.text_secondary })
        .hover(move |s| s.text_color(t.amber))
        .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
            cx.stop_propagation();
            let open_repo = ev.modifiers().platform;
            this.trigger_star_sup(StarBurstOrigin::FeedbackModal, open_repo, cx);
        }))
        .child(squircle_surface(14.0, t.control_bg(), t.border, None))
        .child(squircle_hover_fill("fb-star-sup-grp", 14.0, star_hover_bg))
        .when_some(star_shimmer, |s, el| s.child(el))
        .child(animated_star_icon(
            13.5,
            starred,
            t.muted,
            is_light,
            star_samples,
            StarBurstOrigin::FeedbackModal,
        ))
        .child(if starred { "Starred" } else { "Star Sup" });

    let field_box = |id: &'static str, focused: bool, h: f32| {
        div()
            .id(id)
            .relative()
            .w_full()
            .h(px(h))
            .child(squircle_surface(
                12.0,
                t.chrome_surface(),
                if focused { t.accent } else { t.border },
                None,
            ))
    };
    let title_box = field_box("fb-title-input", title_focused, 36.0)
        .flex()
        .items_center()
        .child(text_field(
            InputId::FeedbackTitle,
            &fm.title,
            "Short summary…",
            FieldStyle::padded(13.0, 14.0, 8.0),
            title_focused,
            cx,
        ));
    let details_box = field_box("fb-details-input", details_focused, 148.0).child(text_field(
        InputId::FeedbackDetails,
        &fm.details,
        "What happened, or what would make Sup better?",
        FieldStyle::padded(13.0, 14.0, 10.0),
        details_focused,
        cx,
    ));

    let card = div()
        .id("feedback-card")
        .relative()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .w(px(540.0))
        .rounded(px(22.0))
        .shadow(modal_shadow())
        .flex()
        .flex_col()
        .child(squircle_surface(
            22.0,
            t.modal_surface,
            t.border_strong,
            Some(t.pane_top_highlight()),
        ))
        .child(
            div()
                .px_6()
                .pt_5()
                .pb_3()
                .flex()
                .items_start()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_size(px(15.5))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(t.text_bright)
                                .child("Send Feedback"),
                        )
                        .child(
                            div().text_xs().text_color(t.muted).child(
                                "Opens an issue in superultrainc/sup with your GitHub account",
                            ),
                        ),
                )
                .child(star_btn),
        )
        .child(
            div()
                .px_6()
                .pb_4()
                .flex()
                .flex_col()
                .gap_3()
                .child(cat_row)
                .child(title_box)
                .child(details_box),
        )
        .child(
            div()
                .px_6()
                .pb_5()
                .flex()
                .items_center()
                .justify_between()
                .child(match fm.err.clone() {
                    Some(err) => div()
                        .flex_1()
                        .min_w_0()
                        .pr_3()
                        .text_xs()
                        .line_height(px(15.0))
                        .line_clamp(2)
                        .text_color(t.red_bright)
                        .child(err),
                    None => div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(t.faint)
                                .child("Submit"),
                        )
                        .child(
                            div()
                                .relative()
                                .h(px(17.0))
                                .px(px(5.0))
                                .rounded(px(5.0))
                                .shadow(t.keycap_shadow())
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(squircle_surface(
                                    5.0,
                                    t.keycap_fill(),
                                    t.keycap_border(),
                                    None,
                                ))
                                .child(div().text_size(px(10.0)).text_color(t.muted).child("⌘↩")),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(t.faint)
                                .child("· Tab next field"),
                        ),
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("fb-cancel")
                                .cursor_pointer()
                                .h(px(30.0))
                                .px_4()
                                .rounded_full()
                                .bg(t.control_bg())
                                .border_1()
                                .border_color(t.border)
                                .shadow(t.pill_shadow())
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .hover(move |s| s.bg(t.surface_hover).text_color(t.text_bright))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dismiss_feedback(cx);
                                }))
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id("fb-submit")
                                .cursor_pointer()
                                .h(px(30.0))
                                // Fits "Submitting…" too, so the label can change without a jump
                                .w(px(112.0))
                                .rounded_full()
                                .bg(pill.fill)
                                .border_1()
                                .border_color(pill.border)
                                .shadow(pill.shadow)
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap_1p5()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(pill.fg)
                                .when(fm.title.text.trim().is_empty(), |s| s.opacity(0.5))
                                .hover(move |s| s.bg(pill.hover_fill))
                                .active(|s| s.opacity(0.85))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.submit_feedback(cx);
                                }))
                                .when(fm.submitting, |s| {
                                    s.child(spinner_icon("fb-submit-spin", 12.0, pill.fg))
                                })
                                .when(fm.sent.is_some(), |s| s.child(check_icon(12.0, pill.fg)))
                                .child(if fm.sent.is_some() {
                                    "Sent"
                                } else if fm.submitting {
                                    "Submitting…"
                                } else {
                                    "Submit Issue"
                                }),
                        ),
                ),
        );

    div()
        .id("feedback-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .bg(t.modal_backdrop())
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(|this, _, _, cx| {
            this.dismiss_feedback(cx);
        }))
        .child(if animate {
            card.with_spring(
                "feedback-modal-pop",
                SpringAnimation::new(SpringConfig::new(460.0, 32.0, 1.0))
                    .to(1.0_f32)
                    .from(0.0_f32)
                    .with_epsilon(0.005),
                |this, p| {
                    let prog = p.clamp(0.0, 1.0);
                    this.mt(px(-10.0 * (1.0 - prog))).opacity(prog)
                },
            )
            .into_any_element()
        } else {
            card.into_any_element()
        })
        .into_any_element()
}

fn summarize_release_notes(raw: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches(['-', '*', '•'])
            .trim()
            .replace("**", "")
            .replace('`', "");
        if cleaned.is_empty() {
            continue;
        }
        lines.push(cleaned);
        if lines.len() >= 4 {
            break;
        }
    }
    lines
}

fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

fn ease_out_expo(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t >= 1.0 {
        1.0
    } else {
        1.0 - 2.0_f32.powf(-10.0 * t)
    }
}

fn ease_in_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        let f = -2.0 * t + 2.0;
        1.0 - (f * f * f) * 0.5
    }
}

fn app_icon_element(size_px: f32) -> AnyElement {
    gpui::img(crate::app_icon::cached_themed_icon_image())
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .into_any_element()
}

fn progress_metrics(downloaded: u64, total: u64) -> (f32, String) {
    let frac = if total > 0 {
        (downloaded as f64 / total as f64).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let size_label = if total > 0 {
        format!(
            "{} / {}",
            format_byte_size(downloaded),
            format_byte_size(total)
        )
    } else {
        format_byte_size(downloaded)
    };
    (frac, size_label)
}

/// Recessed embossed progress bar: dark track cut into the modal surface, 1pt-inset fill sitting
/// inside the groove, and a 0.75pt top-dark → bottom-lit bevel rim overlaid on top.
fn render_inset_progress_bar(
    track_w: f32,
    fraction: Option<f32>,
    t: &crate::theme::Theme,
) -> AnyElement {
    let animate = !crate::theme::is_screenshot_mode();
    let track_bg = with_alpha(hex(0x000000), if t.is_dark { 0.34 } else { 0.18 });
    let fill_color = if t.is_dark {
        with_alpha(t.text_bright, 0.86)
    } else {
        with_alpha(hex(0xffffff), 0.92)
    };
    let bevel_top = with_alpha(hex(0x000000), if t.is_dark { 0.52 } else { 0.18 });
    let bevel_bottom = with_alpha(hex(0xffffff), if t.is_dark { 0.18 } else { 0.90 });

    let inner_max = (track_w - 2.0).max(0.0);
    let inner_el: AnyElement = match fraction {
        Some(frac) => {
            let target_w = (inner_max * frac.clamp(0.0, 1.0)).max(0.0);
            let bar = div().h_full().w(px(target_w)).rounded_full().bg(fill_color);
            if animate {
                // Critically damped zero-bounce spring so streaming chunks glide without restarting.
                bar.with_spring(
                    "upd-inset-progress-w",
                    SpringAnimation::new(SpringConfig::new(180.0, 27.0, 1.0))
                        .to(px(target_w))
                        .with_epsilon(0.25),
                    |this, w| this.w(w),
                )
                .into_any_element()
            } else {
                bar.into_any_element()
            }
        }
        None => {
            let seg_w = inner_max * 0.34;
            let travel = (inner_max - seg_w).max(0.0);
            let pill = div().h_full().w(px(seg_w)).rounded_full().bg(fill_color);
            if animate {
                pill.with_animation(
                    "upd-inset-indeterminate",
                    Animation::new(Duration::from_millis(1200))
                        .repeat()
                        .with_easing(ease_in_out_cubic),
                    move |this, delta| {
                        // Smooth ping-pong inside the recessed groove (ease-in-out on-screen motion).
                        let pos = if delta < 0.5 {
                            delta * 2.0
                        } else {
                            (1.0 - delta) * 2.0
                        };
                        this.ml(px(travel * pos))
                    },
                )
                .into_any_element()
            } else {
                pill.ml(px(travel * 0.35)).into_any_element()
            }
        }
    };

    div()
        .relative()
        .w(px(track_w))
        .h(px(6.0))
        .my_1()
        .rounded_full()
        .overflow_hidden()
        .bg(track_bg)
        .child(
            div()
                .size_full()
                .p(px(1.0))
                .flex()
                .items_center()
                .child(inner_el),
        )
        .child(inset_capsule_bevel(bevel_top, bevel_bottom, 0.75))
        .into_any_element()
}

pub fn render_update_modal(um: &UpdateModalState, cx: &mut Context<SupApp>) -> AnyElement {
    let t = current_theme();
    let animate = !crate::theme::is_screenshot_mode();
    let accent_pill = t.glass_accent_pill();
    let closing = um.closing;

    let can_dismiss = !closing
        && !matches!(
            um.phase,
            UpdatePhase::Verifying { .. } | UpdatePhase::Installing { .. }
        );

    // Matches Sup's standard modal buttons (`render_merge_modal`, `render_confirm_modal`, `render_feedback_modal`).
    let sec_btn = |id: &'static str, label: &'static str| {
        div()
            .id(id)
            .cursor_pointer()
            .flex_1()
            .h(px(30.0))
            .px_4()
            .rounded_full()
            .bg(t.control_bg())
            .border_1()
            .border_color(t.border)
            .shadow(t.pill_shadow())
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(t.text_secondary)
            .hover(move |s| s.bg(t.surface_hover).text_color(t.text_bright))
            .active(|s| s.opacity(0.82))
            .child(label)
    };

    let pri_btn = |id: &'static str, label: &'static str| {
        let pill = accent_pill.clone();
        div()
            .id(id)
            .cursor_pointer()
            .flex_1()
            .h(px(30.0))
            .px_4()
            .rounded_full()
            .bg(pill.fill)
            .border_1()
            .border_color(pill.border)
            .shadow(pill.shadow)
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(pill.fg)
            .hover(move |s| s.bg(pill.hover_fill))
            .active(|s| s.opacity(0.85))
            .active(|s| s.opacity(0.82))
            .child(label)
    };

    let (title, subtitle): (String, String) = match &um.phase {
        UpdatePhase::Checking { current } => (
            "Checking for Updates…".into(),
            format!("Current version {current}"),
        ),
        UpdatePhase::UpToDate { current } => (
            "Sup is Up to Date".into(),
            format!("Version {current} is the latest macOS release"),
        ),
        UpdatePhase::Available {
            current, release, ..
        } => (
            format!("Sup {} is available", release.version),
            format!(
                "You're on {current} · {}",
                format_byte_size(release.zip_size)
            ),
        ),
        UpdatePhase::Downloading {
            release,
            downloaded,
            total,
        } => {
            let (frac, size_lbl) = progress_metrics(*downloaded, *total);
            (
                format!("Downloading Sup {}", release.version),
                if *total > 0 {
                    format!("{size_lbl} · {:.0}%", frac * 100.0)
                } else {
                    size_lbl
                },
            )
        }
        UpdatePhase::Verifying { release, status } => (
            format!("Updating to Sup {}", release.version),
            status.clone(),
        ),
        UpdatePhase::Installing { release } => (
            format!("Installing Sup {}", release.version),
            "Relaunching automatically…".into(),
        ),
        UpdatePhase::Error { .. } => ("Couldn't Complete Update".into(), String::new()),
    };

    let track_w = 312.0_f32;
    let body: Option<AnyElement> = match &um.phase {
        UpdatePhase::Available {
            release,
            target_issue,
            ..
        } => {
            let notes = summarize_release_notes(&release.notes);
            let mut outer = div().w_full().min_w_0().flex().flex_col().gap_2();

            if !notes.is_empty() {
                // Embossed recessed well cut into the modal surface with soft accent dots
                let well_bg = if t.is_dark {
                    with_alpha(hex(0x000000), 0.24)
                } else {
                    with_alpha(hex(0x000000), 0.045)
                };
                let well_border = if t.is_dark {
                    with_alpha(hex(0xffffff), 0.065)
                } else {
                    with_alpha(hex(0x000000), 0.075)
                };
                let well_top = if t.is_dark {
                    with_alpha(hex(0x000000), 0.42)
                } else {
                    with_alpha(hex(0x000000), 0.10)
                };
                let mut rows = div().w_full().min_w_0().flex().flex_col().gap_1p5();
                for line in notes {
                    rows = rows.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_start()
                            .gap_2()
                            .child(
                                div()
                                    .mt(px(6.5))
                                    .size(px(4.0))
                                    .rounded_full()
                                    .flex_none()
                                    .bg(with_alpha(t.accent, 0.80)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.0))
                                    .line_height(px(17.0))
                                    .text_color(t.text_secondary)
                                    .child(line),
                            ),
                    );
                }
                outer = outer.child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .px_3p5()
                        .py_3()
                        .rounded(px(12.0))
                        .child(squircle_surface(12.0, well_bg, well_border, Some(well_top)))
                        .child(rows),
                );
            }
            if let Some(issue) = target_issue {
                outer = outer.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .pt_1()
                        .text_size(px(11.5))
                        .line_height(px(16.0))
                        .text_color(t.amber)
                        .child(issue.clone()),
                );
            }
            Some(outer.into_any_element())
        }
        UpdatePhase::Downloading {
            downloaded, total, ..
        } => {
            let frac = if *total > 0 {
                Some((*downloaded as f64 / *total as f64).clamp(0.0, 1.0) as f32)
            } else {
                None
            };
            Some(render_inset_progress_bar(track_w, frac, &t))
        }
        UpdatePhase::Checking { .. }
        | UpdatePhase::Verifying { .. }
        | UpdatePhase::Installing { .. } => Some(render_inset_progress_bar(track_w, None, &t)),
        UpdatePhase::Error { message, .. } => Some(
            div()
                .w_full()
                .min_w_0()
                .text_center()
                .text_size(px(12.0))
                .line_height(px(17.0))
                .text_color(t.text_secondary)
                .child(message.clone())
                .into_any_element(),
        ),
        UpdatePhase::UpToDate { .. } => None,
    };

    let footer: AnyElement = match &um.phase {
        UpdatePhase::Checking { .. } => div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .child(
                sec_btn("upd-cancel-check", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                    this.close_update_modal(cx);
                })),
            )
            .into_any_element(),
        UpdatePhase::UpToDate { .. } => div()
            .w_full()
            .flex()
            .items_center()
            .child(
                pri_btn("upd-done", "Done").on_click(cx.listener(|this, _, _, cx| {
                    this.close_update_modal(cx);
                })),
            )
            .into_any_element(),
        UpdatePhase::Available {
            release,
            target_issue,
            ..
        } => {
            let rel_for_install = release.clone();
            let open_url = release.html_url.clone();
            let mut row = div().w_full().flex().items_center().gap_2();
            row = row.child(sec_btn("upd-later", "Later").on_click(cx.listener(
                |this, _, _, cx| {
                    this.close_update_modal(cx);
                },
            )));
            if target_issue.is_some() {
                row = row.child(pri_btn("upd-open-gh", "Open Release").on_click(cx.listener(
                    move |this, _, _, cx| {
                        crate::url_handler::open_url_in_browser(&open_url, false);
                        this.close_update_modal(cx);
                    },
                )));
            } else {
                row = row.child(pri_btn("upd-install", "Install & Relaunch").on_click(
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.start_update_install(rel_for_install.clone(), cx);
                    }),
                ));
            }
            row.into_any_element()
        }
        UpdatePhase::Downloading { .. } => div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .child(
                sec_btn("upd-hide", "Hide").on_click(cx.listener(|this, _, _, cx| {
                    this.close_update_modal(cx);
                })),
            )
            .child(
                sec_btn("upd-cancel-dl", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                    this.cancel_update_install(cx);
                })),
            )
            .into_any_element(),
        UpdatePhase::Verifying { .. } | UpdatePhase::Installing { .. } => div()
            .w_full()
            .flex()
            .justify_center()
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(t.faint)
                    .child("Verifying Developer ID signature…"),
            )
            .into_any_element(),
        UpdatePhase::Error { release, .. } => {
            let mut row = div().w_full().flex().items_center().gap_2();
            row = row.child(sec_btn("upd-err-close", "Close").on_click(cx.listener(
                |this, _, _, cx| {
                    this.close_update_modal(cx);
                },
            )));
            if let Some(rel) = release.clone() {
                row = row.child(pri_btn("upd-err-retry", "Try Again").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.start_update_install(rel.clone(), cx);
                    },
                )));
            } else {
                row = row.child(
                    pri_btn("upd-err-recheck", "Try Again").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.open_check_for_updates(cx);
                        },
                    )),
                );
            }
            row.into_any_element()
        }
    };

    let card = div()
        .id("update-modal-card")
        .relative()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .w(px(360.0))
        .px_6()
        .pt_6()
        .pb_5()
        .rounded(px(22.0))
        .shadow(modal_shadow())
        .flex()
        .flex_col()
        .items_center()
        .gap_3p5()
        .child(squircle_surface(
            22.0,
            t.modal_surface,
            t.border_strong,
            Some(t.pane_top_highlight()),
        ))
        .child(app_icon_element(56.0))
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.text_bright)
                        .child(title),
                )
                .when(!subtitle.is_empty(), |s| {
                    s.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(t.muted)
                            .child(subtitle),
                    )
                }),
        )
        .when_some(body, |s, el| s.child(el))
        .child(div().w_full().pt_1().child(footer));

    // Coherent zero-bounce enter/exit curves per animate skill:
    // enter 220ms ease-out-expo (+8px -> 0, opacity 0 -> 1); exit 140ms ease-out-cubic (0 -> +6px, 1 -> 0).
    let card_el: AnyElement = if !animate {
        card.into_any_element()
    } else if closing {
        card.with_animation(
            "update-modal-exit",
            Animation::new(Duration::from_millis(140)).with_easing(ease_out_cubic),
            |this, p| this.mt(px(6.0 * p)).opacity((1.0 - p).clamp(0.0, 1.0)),
        )
        .into_any_element()
    } else {
        card.with_animation(
            "update-modal-enter",
            Animation::new(Duration::from_millis(220)).with_easing(ease_out_expo),
            |this, p| this.mt(px(8.0 * (1.0 - p))).opacity(p.clamp(0.0, 1.0)),
        )
        .into_any_element()
    };

    let backdrop = div()
        .id("update-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .bg(t.modal_backdrop())
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(move |this, _, _, cx| {
            if can_dismiss {
                this.close_update_modal(cx);
            }
        }))
        .child(card_el);

    if !animate {
        backdrop.into_any_element()
    } else if closing {
        backdrop
            .with_animation(
                "update-backdrop-exit",
                Animation::new(Duration::from_millis(140)).with_easing(ease_out_cubic),
                |this, p| this.opacity((1.0 - p).clamp(0.0, 1.0)),
            )
            .into_any_element()
    } else {
        backdrop
            .with_animation(
                "update-backdrop-enter",
                Animation::new(Duration::from_millis(200)).with_easing(ease_out_cubic),
                |this, p| this.opacity(p.clamp(0.0, 1.0)),
            )
            .into_any_element()
    }
}

#[derive(Clone, Debug)]
pub struct ExtensionModalState {
    pub path: Option<std::path::PathBuf>,
    pub browser: crate::url_handler::BrowserExtensionTarget,
    pub copied_url: bool,
    pub copied_path: bool,
    /// Claude Code's global instructions and whether they already hold the PR-link rule.
    pub claude: Option<(std::path::PathBuf, bool)>,
    pub err: Option<String>,
}

impl ExtensionModalState {
    pub fn open() -> Self {
        let (path, err) = match crate::url_handler::install_bundled_extension() {
            Ok(path) => (Some(path), None),
            Err(e) => (None, Some(e)),
        };
        let claude = std::env::var_os("HOME")
            .and_then(|h| crate::agent_links::claude_file(std::path::Path::new(&h)))
            .map(|p| {
                let on = crate::agent_links::is_enabled(&p);
                (p, on)
            });
        Self {
            path,
            browser: crate::url_handler::detect_extension_browser(),
            copied_url: false,
            copied_path: false,
            claude,
            err,
        }
    }
}

fn link_setup_row(
    t: &Theme,
    step: Option<usize>,
    title: impl Into<SharedString>,
    sub: impl Into<SharedString>,
    button: Option<AnyElement>,
) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex()
                .items_start()
                .gap_3()
                .flex_1()
                .min_w_0()
                .when_some(step, |s, n| {
                    s.child(
                        div()
                            .mt(px(1.0))
                            .flex_none()
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded_full()
                            .bg(t.control_bg())
                            .border_1()
                            .border_color(t.border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.text_secondary)
                            .child(n.to_string()),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t.text_bright)
                                .child(title.into()),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(t.muted)
                                .child(sub.into()),
                        ),
                ),
        )
        .children(button)
}

fn link_setup_button(
    t: &Theme,
    id: &'static str,
    label: impl Into<SharedString>,
    done: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let (hover_bg, hover_fg) = (t.surface_hover, t.text_bright);
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .h(px(26.0))
        .px_3()
        .rounded(px(8.0))
        .bg(t.control_bg())
        .border_1()
        .border_color(if done { t.blue } else { t.border })
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(if done { t.blue } else { t.text_secondary })
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
        .on_click(on_click)
        .child(label.into())
        .into_any_element()
}

pub fn render_extension_modal(em: &ExtensionModalState, cx: &mut Context<SupApp>) -> AnyElement {
    let t = current_theme();
    let animate = !crate::theme::is_screenshot_mode();
    let pill = t.glass_tinted_pill(t.blue);
    let ext_url = em.browser.extensions_url;
    let browser_name = em.browser.name.clone();
    let ext_path = em.path.clone();
    let store_url = em.browser.store_url();

    let mut steps: Vec<gpui::Div> = Vec::new();
    if let Some(url) = store_url {
        let bundle = em.browser.bundle_id.clone();
        steps.push(link_setup_row(
            &t,
            Some(1),
            format!("Add the extension to {browser_name}"),
            "One click in the Chrome Web Store",
            Some(link_setup_button(
                &t,
                "ext-store-btn",
                format!("Add to {browser_name}"),
                false,
                move |_, _, cx| {
                    cx.stop_propagation();
                    crate::url_handler::open_url_in_app(&bundle, &url);
                },
            )),
        ));
    } else {
        let (title, sub) = if em.browser.is_firefox {
            (
                format!("Open {ext_url} in {browser_name}"),
                "Paste the copied URL into the address bar",
            )
        } else if em.browser.is_safari {
            (
                format!("Open {ext_url} in a Chromium browser"),
                "Turn on Developer mode in the top right",
            )
        } else {
            (
                format!("Open {ext_url} in {browser_name}"),
                "Paste into the address bar and turn on Developer mode",
            )
        };
        let label = if em.copied_url {
            "✓ Copied".to_string()
        } else if em.browser.is_safari {
            "Copy URL".to_string()
        } else {
            format!("Open {browser_name}")
        };
        let bundle = em.browser.bundle_id.clone();
        let is_safari = em.browser.is_safari;
        steps.push(link_setup_row(
            &t,
            Some(1),
            title,
            sub,
            Some(link_setup_button(
                &t,
                "ext-copy-url-btn",
                label,
                em.copied_url,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(ext_url.to_string()));
                    if !is_safari {
                        crate::url_handler::open_browser_app(&bundle);
                    }
                    if let Some(m) = this.extension_modal.as_mut() {
                        m.copied_url = true;
                    }
                    this.action_status = Some(format!("Copied {ext_url} — paste in address bar"));
                    cx.notify();
                }),
            )),
        ));

        let (title, sub) = if em.browser.is_firefox {
            (
                "Load manifest.json from the revealed folder",
                "Click Load Temporary Add-on… in Firefox",
            )
        } else {
            (
                "Drag the extension folder onto that tab",
                "Or click Load unpacked and paste the copied path",
            )
        };
        let button = ext_path.clone().map(|path| {
            link_setup_button(
                &t,
                "ext-copy-path-btn",
                if em.copied_path {
                    "✓ Copied"
                } else {
                    "Copy Path"
                },
                em.copied_path,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                        path.to_string_lossy().into_owned(),
                    ));
                    if let Some(m) = this.extension_modal.as_mut() {
                        m.copied_path = true;
                    }
                    cx.notify();
                }),
            )
        });
        steps.push(link_setup_row(&t, Some(2), title, sub, button));
    }
    steps.push(link_setup_row(
        &t,
        Some(steps.len() + 1),
        "Try a GitHub PR link",
        "Choose Always allow when the browser asks to open Sup",
        (!em.browser.is_safari).then(|| {
            link_setup_button(
                &t,
                "ext-try-btn",
                "Try a Link",
                false,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.try_pr_link();
                }),
            )
        }),
    ));

    let claude_row = em.claude.clone().map(|(path, on)| {
        div()
            .w_full()
            .mt_1()
            .pt_4()
            .border_t_1()
            .border_color(t.border)
            .flex()
            .flex_col()
            .gap_2()
            .child(link_setup_row(
                &t,
                None,
                "Claude Code",
                if on {
                    "Rule added to ~/.claude/CLAUDE.md"
                } else {
                    "Skip the browser: add this rule to ~/.claude/CLAUDE.md"
                },
                Some(link_setup_button(
                    &t,
                    "ext-claude-btn",
                    if on { "Remove Rule" } else { "Add Rule" },
                    false,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let res = crate::agent_links::set_enabled(&path, !on);
                        if let Some(m) = this.extension_modal.as_mut() {
                            match res {
                                Ok(()) => {
                                    m.claude = Some((path.clone(), !on));
                                    m.err = None;
                                }
                                Err(e) => {
                                    m.err =
                                        Some(format!("Could not update {}: {e}", path.display()))
                                }
                            }
                        }
                        cx.notify();
                    }),
                )),
            ))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .rounded(px(8.0))
                    .bg(t.control_bg())
                    .text_size(px(11.0))
                    .text_color(t.text_secondary)
                    .child(crate::agent_links::RULE),
            )
    });

    let reveal_path = ext_path.clone();
    let needs_folder = em.browser.store_url().is_none();
    let card = div()
        .id("extension-card")
        .relative()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .w(px(540.0))
        .rounded(px(22.0))
        .shadow(modal_shadow())
        .flex()
        .flex_col()
        .child(squircle_surface(
            22.0,
            t.modal_surface,
            t.border_strong,
            Some(t.pane_top_highlight()),
        ))
        .child(
            div()
                .px_6()
                .pt_5()
                .pb_3p5()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_size(px(15.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.text_bright)
                        .child("Open GitHub PR Links in Sup"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(t.muted)
                        .child("Works from Slack, Calendar, Mail, and Terminal"),
                ),
        )
        .child(
            div()
                .px_6()
                .pb_4()
                .flex()
                .flex_col()
                .gap_3()
                .children(steps)
                .when(em.browser.is_safari, |s| {
                    s.child(div().text_size(px(11.5)).text_color(t.muted).child(
                        "Supports Chrome, Helium, Arc, Dia, Brave, Edge, Vivaldi, and Firefox.",
                    ))
                })
                .children(claude_row)
                .when_some(em.err.clone(), |s, err| {
                    s.child(div().text_xs().text_color(t.red_bright).child(err))
                }),
        )
        .child(
            div()
                .px_6()
                .pt_1()
                .pb_5()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(t.faint)
                        .child("Esc to close"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("ext-done-btn")
                                .cursor_pointer()
                                .h(px(30.0))
                                .px_4()
                                .rounded_full()
                                .bg(t.control_bg())
                                .border_1()
                                .border_color(t.border)
                                .shadow(t.pill_shadow())
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .hover(move |s| s.bg(t.surface_hover).text_color(t.text_bright))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.extension_modal = None;
                                    cx.notify();
                                }))
                                .child("Done"),
                        )
                        .when(needs_folder, |s| {
                            s.child(
                                div()
                                    .id("ext-reveal-btn")
                                    .cursor_pointer()
                                    .h(px(30.0))
                                    .px_4()
                                    .rounded_full()
                                    .bg(pill.fill)
                                    .border_1()
                                    .border_color(pill.border)
                                    .shadow(pill.shadow)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(pill.fg)
                                    .hover(move |s| s.bg(pill.hover_fill))
                                    .active(|s| s.opacity(0.85))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(ref p) = reveal_path {
                                            crate::url_handler::reveal_in_finder(p);
                                            this.action_status = Some(
                                            "Revealed extension folder — drag it into your browser"
                                                .to_string(),
                                        );
                                        } else {
                                            crate::url_handler::open_url_in_browser(
                                                crate::url_handler::BROWSER_EXTENSION_URL,
                                                false,
                                            );
                                        }
                                        cx.notify();
                                    }))
                                    .child(if ext_path.is_some() {
                                        "Reveal in Finder"
                                    } else {
                                        "Open Setup Guide"
                                    }),
                            )
                        }),
                ),
        );

    div()
        .id("extension-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .bg(t.modal_backdrop())
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(|this, _, _, cx| {
            this.extension_modal = None;
            cx.notify();
        }))
        .child(if animate {
            card.with_spring(
                "extension-modal-pop",
                SpringAnimation::new(SpringConfig::new(460.0, 32.0, 1.0))
                    .to(1.0_f32)
                    .from(0.0_f32)
                    .with_epsilon(0.005),
                |this, p| {
                    let prog = p.clamp(0.0, 1.0);
                    this.mt(px(-10.0 * (1.0 - prog))).opacity(prog)
                },
            )
            .into_any_element()
        } else {
            card.into_any_element()
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BaseRef, Nodes, ProtectionRule, RepoMergeSettings, Rule, RuleParams};

    fn detail_with(
        merge: bool,
        squash: bool,
        rebase: bool,
        linear: bool,
        ruleset_methods: Vec<&str>,
    ) -> PrDetail {
        let mut rules = Vec::new();
        if !ruleset_methods.is_empty() {
            rules.push(Rule {
                kind: "PULL_REQUEST".into(),
                parameters: Some(RuleParams {
                    allowed_merge_methods: ruleset_methods.into_iter().map(String::from).collect(),
                }),
            });
        }
        PrDetail {
            state: "OPEN".into(),
            merge_state_status: "CLEAN".into(),
            repository: RepoMergeSettings {
                merge_commit_allowed: merge,
                squash_merge_allowed: squash,
                rebase_merge_allowed: rebase,
                viewer_default_merge_method: "SQUASH".into(),
                ..Default::default()
            },
            base_ref: Some(BaseRef {
                rules: Nodes { nodes: rules },
                branch_protection_rule: Some(ProtectionRule {
                    requires_linear_history: linear,
                }),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn test_allowed_merge_methods_respects_linear_history_and_rulesets() {
        let d = detail_with(true, true, true, true, vec![]);
        let ids: Vec<&str> = allowed_merge_methods(&d)
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, vec!["SQUASH", "REBASE"]);

        let d2 = detail_with(true, true, true, false, vec!["SQUASH"]);
        let ids2: Vec<&str> = allowed_merge_methods(&d2)
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids2, vec!["SQUASH"]);
    }

    #[test]
    fn test_merge_block_reasons() {
        let mut d = detail_with(true, true, false, false, vec![]);
        d.merge_state_status = "BLOCKED".into();
        let mut md = MergeModalState::new(PR::default(), Some(&d));
        md.auto = false;
        assert!(md.block_reason(Some(&d)).is_some());
        md.auto = true;
        assert!(md.block_reason(Some(&d)).is_none());

        d.merge_state_status = "DIRTY".into();
        assert!(md.block_reason(Some(&d)).is_some());
    }
}
