//! GitHub data, shaped like the GraphQL replies and the cache files both apps share in ~/.cache/sup.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

pub type Time = DateTime<Utc>;

/// Deserializes JSON `null` as `T::default()` (caches written by the old Go app hold `null` for empty lists).
pub fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    let opt = Option::<T>::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Actor {
    #[serde(deserialize_with = "null_as_default")]
    pub login: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Owner {
    #[serde(deserialize_with = "null_as_default")]
    pub login: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Repository {
    #[serde(deserialize_with = "null_as_default")]
    pub name: String,
    #[serde(deserialize_with = "null_as_default")]
    pub owner: Owner,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RequestedReviewer {
    #[serde(deserialize_with = "null_as_default")]
    pub login: String,
    #[serde(deserialize_with = "null_as_default")]
    pub name: String,
    #[serde(
        skip_serializing_if = "String::is_empty",
        deserialize_with = "null_as_default"
    )]
    pub slug: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewRequest {
    pub requested_reviewer: Option<RequestedReviewer>,
}

impl ReviewRequest {
    /// User login, else team name.
    pub fn name(&self) -> &str {
        match &self.requested_reviewer {
            Some(r) if !r.login.is_empty() => &r.login,
            Some(r) => &r.name,
            None => "",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewRequests {
    #[serde(deserialize_with = "null_as_default")]
    pub total_count: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub nodes: Vec<ReviewRequest>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RowReview {
    pub author: Option<Actor>,
    #[serde(deserialize_with = "null_as_default")]
    pub state: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Nodes<T>
where
    T: Default,
{
    #[serde(
        bound(deserialize = "T: Deserialize<'de>"),
        deserialize_with = "null_as_default"
    )]
    pub nodes: Vec<T>,
}

/// One list row. The list, its filtered view and the warm queue hold the same rows, so
/// this is a shared pointer: cloning is free and writing to a shared row copies it first.
#[derive(Clone, Default, PartialEq)]
pub struct PR(Arc<Pull>);

impl Deref for PR {
    type Target = Pull;
    fn deref(&self) -> &Pull {
        &self.0
    }
}

impl DerefMut for PR {
    fn deref_mut(&mut self) -> &mut Pull {
        Arc::make_mut(&mut self.0)
    }
}

impl From<Pull> for PR {
    fn from(pull: Pull) -> Self {
        Self(Arc::new(pull))
    }
}

impl std::fmt::Debug for PR {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl Serialize for PR {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(s)
    }
}

impl<'de> Deserialize<'de> for PR {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Pull::deserialize(d).map(PR::from)
    }
}

/// The fields of a `PR`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Pull {
    #[serde(deserialize_with = "null_as_default")]
    pub number: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub title: String,
    #[serde(deserialize_with = "null_as_default")]
    pub head_ref_name: String,
    #[serde(deserialize_with = "null_as_default")]
    pub head_ref_oid: String,
    #[serde(deserialize_with = "crate::timeparse::option")]
    pub updated_at: Option<Time>,
    /// Discovered but its stats and review state haven't loaded yet.
    #[serde(
        skip_serializing_if = "std::ops::Not::not",
        deserialize_with = "null_as_default"
    )]
    pub partial: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub is_draft: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub additions: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub deletions: i64,
    pub author: Option<Actor>,
    #[serde(deserialize_with = "null_as_default")]
    pub repository: Repository,
    pub review_decision: Option<String>,
    #[serde(
        skip_serializing_if = "std::ops::Not::not",
        deserialize_with = "null_as_default"
    )]
    pub is_in_merge_queue: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_merge_request: Option<serde_json::Value>,
    #[serde(deserialize_with = "null_as_default")]
    pub review_requests: ReviewRequests,
    #[serde(deserialize_with = "null_as_default")]
    pub reviews: Nodes<RowReview>,
}

impl PR {
    pub fn key(&self) -> String {
        format!(
            "{}/{}#{}",
            self.repository.owner.login, self.repository.name, self.number
        )
    }
    pub fn slug(&self) -> String {
        format!("{}/{}", self.repository.owner.login, self.repository.name)
    }
    pub fn url(&self) -> String {
        format!("https://github.com/{}/pull/{}", self.slug(), self.number)
    }
    pub fn author_login(&self) -> &str {
        self.author.as_ref().map(|a| a.login.as_str()).unwrap_or("")
    }
    pub fn decision(&self) -> &str {
        self.review_decision.as_deref().unwrap_or("")
    }
    pub fn same(&self, o: &PR) -> bool {
        self.number == o.number
            && self.repository.name == o.repository.name
            && self.repository.owner.login == o.repository.owner.login
    }
}

/// List status kinds; order matches Go's `badgeLabels` / `statusKind`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum StatusKind {
    Draft = 0,
    Approved = 1,
    Denied = 2,
    Commented = 3,
    Review = 4,
    Open = 5,
    Pending = 6,
    Merging = 7,
}

impl StatusKind {
    pub fn label(self) -> &'static str {
        match self {
            StatusKind::Draft => "Draft",
            StatusKind::Approved => "Approved",
            StatusKind::Denied => "Denied",
            StatusKind::Commented => "Commented",
            StatusKind::Review => "Review",
            StatusKind::Open => "Open",
            StatusKind::Pending => "Loading",
            StatusKind::Merging => "Merging",
        }
    }

    /// Rank puts PRs closest to merging first (matches Go's `statusRank`).
    pub fn sort_rank(self) -> usize {
        match self {
            StatusKind::Merging => 0,
            StatusKind::Approved => 1,
            StatusKind::Review => 2,
            StatusKind::Commented => 3,
            StatusKind::Denied => 4,
            StatusKind::Open => 5,
            StatusKind::Draft => 6,
            StatusKind::Pending => 7,
        }
    }
}

pub fn status_kind(pr: &PR) -> StatusKind {
    if pr.partial {
        return StatusKind::Pending;
    }
    if pr.is_in_merge_queue || pr.auto_merge_request.is_some() {
        return StatusKind::Merging;
    }
    if pr.is_draft {
        return StatusKind::Draft;
    }
    match pr.decision() {
        "APPROVED" => StatusKind::Approved,
        "CHANGES_REQUESTED" => StatusKind::Denied,
        "REVIEW_REQUIRED" => {
            if let Some(first) = pr.reviews.nodes.first()
                && first.state == "COMMENTED"
            {
                return StatusKind::Commented;
            }
            StatusKind::Review
        }
        _ => {
            if !pr.review_requests.nodes.is_empty() {
                StatusKind::Review
            } else {
                StatusKind::Open
            }
        }
    }
}

pub fn status_label_for_filter(pr: &PR) -> &'static str {
    if pr.is_draft {
        return "draft";
    }
    match pr.decision() {
        "APPROVED" => "approved",
        "CHANGES_REQUESTED" => "denied",
        "REVIEW_REQUIRED" => {
            if let Some(first) = pr.reviews.nodes.first()
                && first.state == "COMMENTED"
            {
                return "commented";
            }
            "review"
        }
        _ => {
            if !pr.review_requests.nodes.is_empty() {
                "review"
            } else {
                "open"
            }
        }
    }
}

pub fn get_reviewer(pr: &PR) -> &str {
    if let Some(rr) = pr.review_requests.nodes.first() {
        let name = rr.name();
        if !name.is_empty() {
            return name;
        }
    }
    if let Some(r) = pr.reviews.nodes.first()
        && let Some(a) = &r.author
        && !a.login.is_empty()
    {
        return &a.login;
    }
    ""
}

pub fn get_requested_reviewer_names(pr: &PR) -> String {
    let names: Vec<&str> = pr
        .review_requests
        .nodes
        .iter()
        .map(|rr| rr.name())
        .filter(|n| !n.is_empty())
        .collect();
    names.join(" ")
}

pub fn get_all_reviewer_names(pr: &PR) -> String {
    let mut names: Vec<&str> = pr
        .review_requests
        .nodes
        .iter()
        .map(|rr| rr.name())
        .filter(|n| !n.is_empty())
        .collect();
    for r in &pr.reviews.nodes {
        if let Some(a) = &r.author
            && !a.login.is_empty()
        {
            names.push(&a.login);
        }
    }
    names.join(" ")
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Comment {
    pub author: Option<Actor>,
    #[serde(deserialize_with = "null_as_default")]
    pub body: String,
    #[serde(rename = "bodyHTML", deserialize_with = "null_as_default")]
    pub body_html: String,
    #[serde(deserialize_with = "crate::timeparse::option")]
    pub created_at: Option<Time>,
    #[serde(deserialize_with = "null_as_default")]
    pub diff_hunk: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Review {
    pub author: Option<Actor>,
    #[serde(deserialize_with = "null_as_default")]
    pub state: String,
    #[serde(deserialize_with = "null_as_default")]
    pub body: String,
    #[serde(rename = "bodyHTML", deserialize_with = "null_as_default")]
    pub body_html: String,
    #[serde(deserialize_with = "crate::timeparse::option")]
    pub submitted_at: Option<Time>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewThread {
    /// Empty in data cached before replies and resolving needed it.
    #[serde(deserialize_with = "null_as_default")]
    pub id: String,
    #[serde(deserialize_with = "null_as_default")]
    pub path: String,
    pub line: Option<i64>,
    pub start_line: Option<i64>,
    pub original_line: Option<i64>,
    #[serde(deserialize_with = "null_as_default")]
    pub diff_side: String,
    #[serde(deserialize_with = "null_as_default")]
    pub is_resolved: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub is_outdated: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub comments: Nodes<Comment>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WorkflowName {
    #[serde(deserialize_with = "null_as_default")]
    pub name: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct WorkflowRun {
    /// REST run id.
    #[serde(deserialize_with = "null_as_default")]
    pub database_id: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub workflow: WorkflowName,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct CheckSuite {
    pub conclusion: Option<String>,
    pub workflow_run: Option<WorkflowRun>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct CheckContext {
    #[serde(rename = "__typename", deserialize_with = "null_as_default")]
    pub typename: String,
    #[serde(deserialize_with = "null_as_default")]
    pub name: String,
    pub conclusion: Option<String>,
    pub status: Option<String>,
    #[serde(deserialize_with = "null_as_default")]
    pub context: String,
    #[serde(deserialize_with = "null_as_default")]
    pub state: String,
    pub check_suite: Option<CheckSuite>,
}

impl CheckContext {
    /// "Workflow / job" for Actions runs, like GitHub's checks list.
    pub fn display_name(&self) -> String {
        if self.typename == "StatusContext" {
            return self.context.clone();
        }
        match self
            .check_suite
            .as_ref()
            .and_then(|s| s.workflow_run.as_ref())
        {
            Some(r) if !r.workflow.name.is_empty() => {
                format!("{} / {}", r.workflow.name, self.name)
            }
            _ => self.name.clone(),
        }
    }
    pub fn result(&self) -> String {
        if self.typename == "StatusContext" {
            return self.state.clone();
        }
        match (&self.conclusion, &self.status) {
            (Some(c), _) if !c.is_empty() => c.clone(),
            (_, Some(s)) => s.clone(),
            _ => String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CommitAuthor {
    #[serde(deserialize_with = "null_as_default")]
    pub name: String,
    pub user: Option<Actor>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RollupState {
    #[serde(deserialize_with = "null_as_default")]
    pub state: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct CommitInfo {
    #[serde(deserialize_with = "null_as_default")]
    pub abbreviated_oid: String,
    #[serde(deserialize_with = "null_as_default")]
    pub message_headline: String,
    #[serde(deserialize_with = "crate::timeparse::option")]
    pub committed_date: Option<Time>,
    #[serde(deserialize_with = "null_as_default")]
    pub author: CommitAuthor,
    pub status_check_rollup: Option<RollupState>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PrCommit {
    #[serde(deserialize_with = "null_as_default")]
    pub commit: CommitInfo,
}
impl PrCommit {
    pub fn author_name(&self) -> &str {
        match &self.commit.author.user {
            Some(u) if !u.login.is_empty() => &u.login,
            _ => &self.commit.author.name,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Label {
    #[serde(deserialize_with = "null_as_default")]
    pub name: String,
    #[serde(deserialize_with = "null_as_default")]
    pub color: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PrFile {
    #[serde(deserialize_with = "null_as_default")]
    pub path: String,
    #[serde(deserialize_with = "null_as_default")]
    pub additions: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub deletions: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Rollup {
    #[serde(deserialize_with = "null_as_default")]
    pub state: String,
    #[serde(deserialize_with = "null_as_default")]
    pub contexts: Nodes<CheckContext>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct HeadCommitInfo {
    /// Runs held for approval have no check runs yet, so only their suites report them.
    #[serde(deserialize_with = "null_as_default")]
    pub check_suites: Nodes<CheckSuite>,
    pub status_check_rollup: Option<Rollup>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct HeadCommit {
    #[serde(deserialize_with = "null_as_default")]
    pub commit: HeadCommitInfo,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct HeadCommits {
    #[serde(deserialize_with = "null_as_default")]
    pub total_count: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub nodes: Vec<HeadCommit>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct RepoMergeSettings {
    #[serde(deserialize_with = "null_as_default")]
    pub viewer_permission: String,
    #[serde(deserialize_with = "null_as_default")]
    pub merge_commit_allowed: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub squash_merge_allowed: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub rebase_merge_allowed: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub viewer_default_merge_method: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct RuleParams {
    #[serde(deserialize_with = "null_as_default")]
    pub allowed_merge_methods: Vec<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Rule {
    #[serde(rename = "type", deserialize_with = "null_as_default")]
    pub kind: String,
    pub parameters: Option<RuleParams>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct ProtectionRule {
    #[serde(deserialize_with = "null_as_default")]
    pub requires_linear_history: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct BaseRef {
    #[serde(deserialize_with = "null_as_default")]
    pub rules: Nodes<Rule>,
    pub branch_protection_rule: Option<ProtectionRule>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct AutoMerge {
    #[serde(deserialize_with = "null_as_default")]
    pub merge_method: String,
}

impl ReviewThread {
    /// Adds a comment just posted, unless a refetch already brought it in.
    pub fn add_reply(&mut self, reply: Comment) {
        let known = self.comments.nodes.iter().any(|c| {
            (c.created_at, &c.author, &c.body) == (reply.created_at, &reply.author, &reply.body)
        });
        if !known {
            self.comments.nodes.push(reply);
        }
    }
}

/// Everything the PR view shows.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct PrDetail {
    #[serde(deserialize_with = "null_as_default")]
    pub title: String,
    #[serde(deserialize_with = "null_as_default")]
    pub body: String,
    #[serde(rename = "bodyHTML", deserialize_with = "null_as_default")]
    pub body_html: String,
    #[serde(deserialize_with = "null_as_default")]
    pub url: String,
    #[serde(deserialize_with = "null_as_default")]
    pub state: String,
    #[serde(deserialize_with = "null_as_default")]
    pub is_draft: bool,
    #[serde(deserialize_with = "crate::timeparse::option")]
    pub created_at: Option<Time>,
    pub author: Option<Actor>,
    #[serde(deserialize_with = "null_as_default")]
    pub base_ref_name: String,
    #[serde(deserialize_with = "null_as_default")]
    pub head_ref_name: String,
    #[serde(deserialize_with = "null_as_default")]
    pub additions: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub deletions: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub changed_files: i64,
    pub review_decision: Option<String>,
    #[serde(deserialize_with = "null_as_default")]
    pub mergeable: String,
    #[serde(deserialize_with = "null_as_default")]
    pub head_ref_oid: String,
    #[serde(deserialize_with = "null_as_default")]
    pub id: String,
    #[serde(rename = "isCrossRepository", deserialize_with = "null_as_default")]
    pub is_cross_repo: bool,
    #[serde(deserialize_with = "crate::timeparse::option")]
    pub updated_at: Option<Time>,
    #[serde(deserialize_with = "null_as_default")]
    pub merge_state_status: String,
    #[serde(deserialize_with = "null_as_default")]
    pub viewer_can_merge_as_admin: bool,
    pub auto_merge_request: Option<AutoMerge>,
    #[serde(deserialize_with = "null_as_default")]
    pub repository: RepoMergeSettings,
    pub base_ref: Option<BaseRef>,
    #[serde(deserialize_with = "null_as_default")]
    pub labels: Nodes<Label>,
    #[serde(deserialize_with = "null_as_default")]
    pub assignees: Nodes<Actor>,
    #[serde(deserialize_with = "null_as_default")]
    pub all_commits: Nodes<PrCommit>,
    #[serde(deserialize_with = "null_as_default")]
    pub review_requests: Nodes<ReviewRequest>,
    #[serde(deserialize_with = "null_as_default")]
    pub files: Nodes<PrFile>,
    #[serde(deserialize_with = "null_as_default")]
    pub commits: HeadCommits,
    #[serde(deserialize_with = "null_as_default")]
    pub comments: Nodes<Comment>,
    #[serde(deserialize_with = "null_as_default")]
    pub reviews: Nodes<Review>,
    #[serde(deserialize_with = "null_as_default")]
    pub review_threads: Nodes<ReviewThread>,
}

impl PrDetail {
    pub fn checks(&self) -> &[CheckContext] {
        self.commits
            .nodes
            .last()
            .and_then(|c| c.commit.status_check_rollup.as_ref())
            .map(|r| r.contexts.nodes.as_slice())
            .unwrap_or(&[])
    }
    /// Actions run ids on the head commit that the viewer can approve to run.
    pub fn runs_awaiting_approval(&self) -> Vec<i64> {
        let can_approve = matches!(
            self.repository.viewer_permission.as_str(),
            "WRITE" | "MAINTAIN" | "ADMIN"
        );
        if self.state != "OPEN" || !can_approve {
            return Vec::new();
        }
        self.commits
            .nodes
            .last()
            .map(|c| c.commit.check_suites.nodes.as_slice())
            .unwrap_or(&[])
            .iter()
            .filter(|s| s.conclusion.as_deref() == Some("ACTION_REQUIRED"))
            .filter_map(|s| s.workflow_run.as_ref())
            .map(|r| r.database_id)
            .filter(|&id| id > 0)
            .collect()
    }

    /// Shows just-approved runs as queued checks until the next fetch brings their real jobs.
    pub fn queue_approved_runs(&mut self) {
        let Some(c) = self.commits.nodes.last_mut() else {
            return;
        };
        let checks = &mut c
            .commit
            .status_check_rollup
            .get_or_insert_default()
            .contexts
            .nodes;
        for s in &mut c.commit.check_suites.nodes {
            if s.conclusion.as_deref() == Some("ACTION_REQUIRED")
                && let Some(run) = &s.workflow_run
            {
                checks.push(CheckContext {
                    typename: "CheckRun".into(),
                    name: run.workflow.name.clone(),
                    status: Some("QUEUED".into()),
                    ..Default::default()
                });
                s.conclusion = None;
            }
        }
    }

    #[allow(dead_code)]
    pub fn rollup_state(&self) -> String {
        self.commits
            .nodes
            .last()
            .and_then(|c| c.commit.status_check_rollup.as_ref())
            .map(|r| r.state.clone())
            .unwrap_or_default()
    }
}

pub fn login(a: &Option<Actor>) -> &str {
    a.as_ref().map(|a| a.login.as_str()).unwrap_or("ghost")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed from a real reply: the rollup lists only third-party checks while Actions waits.
    fn waiting_detail(state: &str, permission: &str) -> PrDetail {
        serde_json::from_value(serde_json::json!({
            "state": state,
            "repository": { "viewerPermission": permission },
            "commits": { "nodes": [{ "commit": {
                "statusCheckRollup": { "state": "SUCCESS", "contexts": { "nodes": [
                    { "__typename": "CheckRun", "name": "DCO", "conclusion": "SUCCESS", "status": "COMPLETED" }
                ] } },
                "checkSuites": { "nodes": [
                    { "conclusion": "SUCCESS", "workflowRun": { "databaseId": 1, "workflow": { "name": "Label" } } },
                    { "conclusion": "ACTION_REQUIRED", "workflowRun": { "databaseId": 51107601153i64, "workflow": { "name": "Lint" } } },
                    { "conclusion": "ACTION_REQUIRED", "workflowRun": { "databaseId": 51107601466i64, "workflow": { "name": "Test" } } },
                    { "conclusion": "ACTION_REQUIRED", "workflowRun": null },
                    { "conclusion": null, "workflowRun": { "databaseId": 2, "workflow": { "name": "Running" } } }
                ] }
            } }] }
        }))
        .unwrap()
    }

    #[test]
    fn test_runs_awaiting_approval() {
        let mut d = waiting_detail("OPEN", "WRITE");
        assert_eq!(d.runs_awaiting_approval(), vec![51107601153, 51107601466]);
        d.queue_approved_runs();
        assert!(d.runs_awaiting_approval().is_empty());
        let checks: Vec<_> = d
            .checks()
            .iter()
            .map(|c| (c.display_name(), c.result()))
            .collect();
        assert_eq!(
            checks,
            [("DCO", "SUCCESS"), ("Lint", "QUEUED"), ("Test", "QUEUED")]
                .map(|(n, r)| (n.to_string(), r.to_string()))
        );
    }

    #[test]
    fn test_runs_awaiting_approval_needs_open_pr_and_write_access() {
        for p in ["READ", "TRIAGE", ""] {
            assert!(
                waiting_detail("OPEN", p)
                    .runs_awaiting_approval()
                    .is_empty()
            );
        }
        for p in ["WRITE", "MAINTAIN", "ADMIN"] {
            assert_eq!(waiting_detail("OPEN", p).runs_awaiting_approval().len(), 2);
        }
        assert!(
            waiting_detail("MERGED", "ADMIN")
                .runs_awaiting_approval()
                .is_empty()
        );
        assert!(PrDetail::default().runs_awaiting_approval().is_empty());
    }
}
