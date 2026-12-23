//! App state, messages, and everything that changes state.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use sup_core::cache::{
    self, AUTO_REFRESH_EVERY, DETAIL_FRESH_FOR, DETAIL_TRUST_UNCHANGED, FOCUS_REFRESH_AFTER,
    HOVER_DELAY, LoadedDiskCache,
};
use sup_core::diffparse::{DiffFile, parse_unified_diff};
use sup_core::filter::FilterState;
use sup_core::github::{self, FileByteSizes, MergeOutcome, MetaCache, PrStub, ReviewerCandidate};
use sup_core::highlight;
use sup_core::model::{PR, PrDetail, StatusKind, status_kind};
use sup_core::sort::{SortColumn, SortState, sort_prs};

use crate::comment::CommentDialog;
use crate::detail::{DetailView, Tab};
use crate::feedback::Feedback;
use crate::gallery::Gallery;
use crate::merge::MergeDialog;
use crate::palette::Palette;
use crate::picker::{self, ReviewerPicker};
use crate::signin::{SignIn, SignInStep, needs_sign_in};
use crate::term::{Key, Mouse};
use crate::updating::Update;
use crate::{ansi, demo, images, kitty, sys, theme, update};

pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const WARM_CONCURRENCY: usize = 6;

/// Byte sizes by file path.
pub type BinarySizes = HashMap<String, FileByteSizes>;

/// Errors cross threads as display text.
pub type Res<T> = Result<T, String>;

pub fn text_err<T>(r: anyhow::Result<T>) -> Res<T> {
    // `gh` and curl-style errors can carry newlines or escapes; a status is one plain line.
    r.map_err(|e| {
        let text = github::strip_controls(&format!("{e:#}"));
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    })
}

/// A write that finished: what it was, for the status line and the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Done {
    Merged {
        method: &'static str,
        auto: bool,
        outcome: MergeOutcome,
    },
    Closed,
    Draft(bool),
}

pub struct Fetched<T> {
    pub key: String,
    pub result: Res<T>,
}

pub struct DetailData {
    pub detail: Arc<PrDetail>,
    pub raw: Arc<[u8]>,
    /// Hash of the detail minus the image URLs GitHub re-signs on every fetch.
    pub fp: u64,
}

pub struct PatchData {
    pub patch: Arc<str>,
    pub head: String,
    /// Parsed only when the diff is about to be shown.
    pub files: Option<Arc<Vec<DiffFile>>>,
}

pub struct DiskData {
    pub key: String,
    pub cache: LoadedDiskCache,
    pub patch: Option<PatchData>,
}

pub struct WarmDone {
    pub pr: PR,
    pub disk: Option<DiskData>,
    pub detail: Option<Fetched<DetailData>>,
    pub patch: Option<Fetched<PatchData>>,
}

pub enum Msg {
    Key(Key),
    Mouse(Mouse),
    Resize(usize, usize),
    Focus,
    /// Continued after being stopped.
    Resumed,
    Quit,
    StartRefresh,
    Discovered(u64, Res<Vec<PrStub>>),
    /// Full rows; the id is the refresh they belong to, if any.
    Rows(Option<u64>, Res<Vec<PR>>),
    AutoRefresh(u64),
    ClockTick,
    SavePrs,
    SpinnerTick,
    PaletteTick,
    Hover(u64, PR),
    Meta(Vec<String>, String),
    OpenPr(PR),
    Detail(Fetched<DetailData>),
    Patch(Fetched<PatchData>),
    PatchParsed(String, Arc<str>, Arc<Vec<DiffFile>>),
    Disk(DiskData),
    Image(images::Loaded),
    Warm(Box<WarmDone>),
    People(Fetched<Vec<ReviewerCandidate>>),
    ReviewersSaved(PR, Res<()>),
    /// Action, PR, the text sent (kept in case it's rejected), and the outcome.
    Reviewed(&'static str, PR, String, Res<()>),
    Done(PR, Done, Res<()>),
    BranchDeleted(Res<()>),
    UpdateAvailable(String),
    OpenUpdate,
    UpdateChecked(Res<update::Found>),
    UpdateInstalled(String, Res<PathBuf>),
    OpenFeedback,
    /// The text sent, kept in case it's rejected, and the new issue.
    FeedbackSent(String, Res<(u64, String)>),
    Star,
    StarChecked(bool),
    StarSaved(Res<()>),
    OpenSignIn,
    /// The attempt it belongs to, and what happened.
    SignIn(u64, SignInStep),
    SignOut,
    ConfirmWorkflows(PR),
    /// How many runs were approved.
    WorkflowsApproved(PR, usize, Res<()>),
    /// Refetches a PR's detail.
    Refetch(PR),
    /// PR key, head commit, sizes.
    BinarySizes(String, String, Res<BinarySizes>),
    CopyTitle(PR),
    Sort(usize),
    RepoJump(Option<usize>),
    Checkout(PR),
}

// Only a few exist at a time, so their size doesn't matter.
#[allow(clippy::large_enum_variant)]
pub enum Cmd {
    /// Runs on its own thread.
    Task(Box<dyn FnOnce() -> Option<Msg> + Send>),
    /// The same, for changes on GitHub: quitting waits for these.
    Write(Box<dyn FnOnce() -> Msg + Send>),
    After(Duration, Msg),
}

/// What's known about one PR, so its view opens instantly and revalidates behind.
#[derive(Default)]
pub struct Entry {
    pub detail: Option<Arc<PrDetail>>,
    fp: u64,
    pub detail_at: Option<DateTime<Utc>>,
    detail_pending: bool,

    patch: Option<Arc<str>>,
    pub head: String,
    patch_pending: bool,
    pub files: Option<Arc<Vec<DiffFile>>>,
    parsing: bool,

    /// Sizes of the diff's binary files, and the head commit they're for.
    sizes: Option<(String, Arc<BinarySizes>)>,
}

impl Entry {
    pub fn detail_fresh(&self, pr: &PR) -> bool {
        let (Some(d), Some(at)) = (&self.detail, self.detail_at) else {
            return false;
        };
        // A clock that moved backwards makes the age negative; treat that as stale.
        let Ok(age) = (Utc::now() - at).to_std() else {
            return false;
        };
        // Checks and mergeability change without bumping updatedAt, so trust it only so long.
        age < DETAIL_FRESH_FOR
            || (pr.updated_at.is_some()
                && d.updated_at == pr.updated_at
                && age < DETAIL_TRUST_UNCHANGED)
    }

    pub fn patch_fresh(&self, pr: &PR) -> bool {
        self.patch.is_some() && !pr.head_ref_oid.is_empty() && self.head == pr.head_ref_oid
    }
}

pub struct Config {
    pub demo: bool,
    pub mine: bool,
    pub orgs: Vec<String>,
    pub current_user: String,
    pub open: Option<PR>,
    /// There's no GitHub login yet, so start by asking for one.
    pub signed_out: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirm {
    Approve,
    Close,
    Draft,
    Ready,
    /// The workflow runs held when the dialog opened; later ones aren't approved unseen.
    Workflows(Vec<i64>),
}

/// Dialogs about sup itself.
pub enum Dialog {
    Feedback(Feedback),
    /// Shows `App::update`.
    Update,
    SignIn(SignIn),
}

pub struct App {
    pub demo: bool,
    pub mine: bool,
    orgs: Vec<String>,
    pub current_user: String,

    pub prs: Vec<PR>,
    pub filtered: Vec<PR>,
    pub cursor: usize,
    pub filter: FilterState,
    pub filter_mode: bool,
    pub sort: SortState,
    pub width: usize,
    pub height: usize,
    pub err: Option<String>,
    pub loading: bool,
    pub refreshing: bool,
    pub quitting: bool,
    /// PR to check out once the UI has closed.
    pub checkout: Option<PR>,
    /// A newly installed version to start once the UI has closed.
    pub restart: Option<PathBuf>,

    pub dialog: Option<Dialog>,
    pub feedback_draft: Option<Feedback>,
    pub starred: bool,
    pub update: Update,
    /// The newer release, if there is one.
    pub update_tag: Option<String>,
    pub signed_out: bool,
    /// Signed out on purpose, so replies to that login's requests are dropped.
    forgotten: bool,
    /// Counts sign-in attempts, so replies to a cancelled one are ignored.
    pub sign_in_id: u64,
    /// The PR named on the command line, held until there's a login.
    open_later: Option<PR>,
    /// PRs with a workflow approval in flight.
    approving: HashSet<String>,

    pub confirm: Option<(Confirm, PR)>,
    /// Result of the last action, shown until the next key.
    pub status: String,
    pub help: bool,
    pub help_scroll: usize,
    pub palette: Option<Palette>,
    pub merge: Option<MergeDialog>,
    pub comment: Option<CommentDialog>,
    /// Unsent comment text, by action and PR.
    pub drafts: HashMap<String, String>,
    /// Merges in flight: PR key to number.
    pub merging: HashMap<String, i64>,
    pub gallery: Option<Gallery>,
    pub detail: Option<DetailView>,
    pub preview_on: bool,
    pub preview: Option<DetailView>,

    pub spinner: usize,
    spinning: bool,
    refresh_id: u64,
    discovered: HashMap<String, ()>,
    pending_discover: usize,
    discover_failed: bool,
    pending_rows: usize,
    pub last_refresh: Option<Instant>,
    pub update_hint: String,
    pub cache: HashMap<String, Entry>,
    hover_seq: u64,
    warm_queue: VecDeque<PR>,
    warm_in_flight: usize,
    pub prs_dirty: bool,
    save_scheduled: bool,

    pub cmds: Vec<Cmd>,
    /// Writes to GitHub still running; quitting waits for them.
    pub writes: usize,
}

impl App {
    pub fn new(cfg: Config) -> App {
        let mut app = App {
            demo: cfg.demo,
            mine: cfg.mine,
            orgs: cfg.orgs,
            current_user: cfg.current_user,
            prs: Vec::new(),
            filtered: Vec::new(),
            cursor: 0,
            filter: FilterState::default(),
            filter_mode: false,
            sort: SortState::default(),
            width: 0,
            height: 0,
            err: None,
            loading: true,
            refreshing: false,
            quitting: false,
            checkout: None,
            restart: None,
            dialog: None,
            feedback_draft: None,
            starred: false,
            update: Update::Idle,
            update_tag: None,
            signed_out: cfg.signed_out,
            forgotten: false,
            sign_in_id: 0,
            open_later: None,
            approving: HashSet::new(),
            confirm: None,
            status: String::new(),
            help: false,
            help_scroll: 0,
            palette: None,
            merge: None,
            comment: None,
            drafts: HashMap::new(),
            merging: HashMap::new(),
            gallery: None,
            detail: None,
            preview_on: false,
            preview: None,
            spinner: 0,
            spinning: false,
            refresh_id: 0,
            discovered: HashMap::new(),
            pending_discover: 0,
            discover_failed: false,
            pending_rows: 0,
            last_refresh: None,
            update_hint: String::new(),
            cache: HashMap::new(),
            hover_seq: 0,
            warm_queue: VecDeque::new(),
            warm_in_flight: 0,
            prs_dirty: false,
            save_scheduled: false,
            cmds: Vec::new(),
            writes: 0,
        };
        if app.signed_out {
            app.loading = false;
            app.err = Some("not signed in to GitHub".into());
            app.open_later = cfg.open;
            app.open_sign_in();
            return app;
        }
        if !app.demo
            && let Some(cached) = cache::load_cached_prs()
        {
            app.set_prs(cached);
            app.loading = false;
            app.refreshing = true;
        }
        if let Some(pr) = cfg.open {
            app.after(Duration::ZERO, Msg::OpenPr(pr));
        }
        app
    }

    /// Replaces the list, as at startup.
    pub fn set_prs(&mut self, mut prs: Vec<PR>) {
        sort_prs(&mut prs, self.sort);
        self.filter = FilterState::new(&prs);
        self.filtered = prs.clone();
        self.prs = prs;
        self.cursor = 0;
    }

    /// Queues the work every session starts with.
    pub fn start(&mut self) {
        self.after(Duration::from_secs(30), Msg::ClockTick);
        if !self.demo {
            self.task(|| update::check_for_update().map(Msg::UpdateAvailable));
        }
        if self.signed_out {
            return;
        }
        self.after(Duration::ZERO, Msg::StartRefresh);
        if self.demo {
            return;
        }
        self.check_starred();
        let (orgs, user) = (self.orgs.clone(), self.current_user.clone());
        let keep_orgs = self.keeps_orgs();
        self.task(move || {
            let (mut orgs, mut user) = (orgs, user);
            if let Ok((login, fetched)) = github::fetch_viewer() {
                if !login.is_empty() {
                    user = login;
                }
                // Always the real orgs, so one `SUP_ORG=x sup` doesn't change the next run.
                cache::save_cached_meta(&MetaCache {
                    orgs: fetched.clone(),
                    current_user: user.clone(),
                });
                if !keep_orgs && !fetched.is_empty() {
                    orgs = fetched;
                }
            }
            Some(Msg::Meta(orgs, user))
        });
    }

    /// Whether the orgs come from the command line or environment, not the account.
    fn keeps_orgs(&self) -> bool {
        self.mine || !env("SUP_ORG").is_empty()
    }

    /// Starts over as a freshly signed-in user.
    pub fn signed_in(&mut self, user: String, orgs: Vec<String>) {
        self.signed_out = false;
        self.forgotten = false;
        self.err = None;
        self.current_user = user;
        if !self.keeps_orgs() {
            self.orgs = orgs;
        }
        self.loading = self.prs.is_empty();
        self.start_refresh();
        self.check_starred();
        if let Some(pr) = self.open_later.take() {
            self.after(Duration::ZERO, Msg::OpenPr(pr));
        }
    }

    /// Drops everything loaded with the login that's gone.
    pub fn clear_session(&mut self) {
        // Replies still on their way belong to it too.
        self.refresh_id += 1;
        self.set_prs(Vec::new());
        self.detail = None;
        self.forgotten = true;
        self.preview_on = false;
        self.preview = None;
        self.current_user.clear();
        self.approving.clear();
        self.cache.clear();
        self.warm_queue.clear();
        self.loading = false;
        self.refreshing = false;
        self.prs_dirty = false;
        self.starred = false;
    }

    pub fn task(&mut self, f: impl FnOnce() -> Option<Msg> + Send + 'static) {
        self.cmds.push(Cmd::Task(Box::new(f)));
    }

    /// A task that changes something on GitHub.
    pub fn write(&mut self, f: impl FnOnce() -> Msg + Send + 'static) {
        self.writes += 1;
        self.cmds.push(Cmd::Write(Box::new(f)));
    }

    pub fn after(&mut self, d: Duration, msg: Msg) {
        self.cmds.push(Cmd::After(d, msg));
    }

    pub fn spin(&mut self) {
        if !self.spinning {
            self.spinning = true;
            self.after(Duration::from_millis(80), Msg::SpinnerTick);
        }
    }

    pub fn spinner_frame(&self) -> &'static str {
        SPINNER[self.spinner % SPINNER.len()]
    }

    /// Handles one message, then brings every visible view up to date.
    pub fn update(&mut self, msg: Msg) {
        kitty::begin_frame();
        if matches!(
            msg,
            Msg::Reviewed(..)
                | Msg::Done(..)
                | Msg::ReviewersSaved(..)
                | Msg::BranchDeleted(_)
                | Msg::FeedbackSent(..)
                | Msg::StarSaved(_)
                | Msg::WorkflowsApproved(..)
        ) {
            self.writes = self.writes.saturating_sub(1);
        }
        self.handle(msg);
        let height = self.height;
        // Freed images leave placeholders pointing at nothing; render those views again.
        let gen_now = kitty::evictions();
        for v in [&mut self.detail, &mut self.preview].into_iter().flatten() {
            if v.kitty_gen != gen_now {
                v.kitty_gen = gen_now;
                v.invalidate_all();
            }
        }
        if let Some(v) = &mut self.detail {
            v.ensure();
            v.clamp_scroll(height);
        }
        self.sync_preview();
        if self.detail.is_none() {
            self.gallery = None;
        }
        if let Some(g) = &mut self.gallery {
            g.layout(self.width, self.height);
        }
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Key(k) => self.handle_key(k),
            Msg::Mouse(m) => self.handle_mouse(m),
            Msg::Resize(w, h) => {
                self.width = w;
                self.height = h;
                if let Some(v) = &mut self.detail {
                    v.rebuild(w);
                }
            }
            Msg::Quit => self.quitting = true,
            // Turned into a resize before it gets here.
            Msg::Resumed => {}
            Msg::Focus => {
                let stale = self
                    .last_refresh
                    .is_none_or(|t| t.elapsed() > FOCUS_REFRESH_AFTER);
                if !self.refreshing && stale {
                    self.start_refresh();
                }
            }
            Msg::StartRefresh => {
                self.start_refresh();
                self.schedule_prefetch();
                self.enqueue_warm();
            }
            Msg::AutoRefresh(id) => {
                // Only if nothing refreshed since this timer was set.
                if id == self.refresh_id && !self.refreshing {
                    self.start_refresh();
                }
            }
            // Loaded with a login that has since gone.
            Msg::Discovered(..) | Msg::Rows(..) if self.signed_out => {}
            Msg::Warm(_) if self.forgotten => self.warm_in_flight -= 1,
            Msg::Detail(_)
            | Msg::Patch(_)
            | Msg::PatchParsed(..)
            | Msg::Disk(_)
            | Msg::BinarySizes(..)
            | Msg::People(_)
            | Msg::Meta(..)
            | Msg::StarChecked(_)
            | Msg::Hover(..)
            | Msg::Refetch(_)
                if self.forgotten => {}
            Msg::Discovered(id, r) => self.handle_discovered(id, r),
            Msg::Rows(id, r) => self.handle_rows(id, r),
            Msg::ClockTick => self.after(Duration::from_secs(30), Msg::ClockTick),
            Msg::SavePrs => {
                self.save_scheduled = false;
                if std::mem::take(&mut self.prs_dirty) {
                    cache::save_cached_prs(&self.prs);
                }
            }
            Msg::SpinnerTick => {
                self.spinning = false;
                if self.busy() {
                    self.spinner = (self.spinner + 1) % SPINNER.len();
                    self.spin();
                }
            }
            Msg::PaletteTick => {
                if let Some(p) = &mut self.palette
                    && p.step()
                {
                    self.after(Palette::FRAME, Msg::PaletteTick);
                }
            }
            Msg::Hover(seq, pr) => self.handle_hover(seq, pr),
            Msg::Meta(orgs, user) => {
                if !orgs.is_empty() && orgs != self.orgs {
                    self.orgs = orgs;
                    self.start_refresh();
                }
                if !user.is_empty() {
                    self.current_user = user;
                }
            }
            Msg::OpenPr(pr) => {
                if let Some(known) = self.prs.iter().find(|p| p.same(&pr)).cloned() {
                    self.open_detail(known);
                } else {
                    // Not in the list yet: open the stub and fill in its row.
                    self.open_detail(pr.clone());
                    self.fetch_rows(vec![pr], None);
                }
            }
            Msg::Detail(f) => self.handle_detail(f, true),
            Msg::Patch(f) => self.handle_patch(f),
            Msg::PatchParsed(key, patch, files) => self.handle_parsed(key, patch, files),
            Msg::Disk(d) => self.handle_disk(d, true),
            Msg::Image(loaded) => {
                images::store_loaded(loaded);
                for v in [&mut self.detail, &mut self.preview].into_iter().flatten() {
                    v.invalidate_images();
                }
            }
            Msg::Warm(w) => self.handle_warm(*w),
            Msg::People(f) => self.handle_people(f),
            Msg::ReviewersSaved(pr, r) => {
                if let Err(e) = r {
                    self.status = format!("Error: {e}");
                }
                // Either way, reload so the view matches GitHub (and undoes a failed change).
                self.reload_pr(&pr);
            }
            Msg::Reviewed(action, pr, body, r) => self.handle_reviewed(action, pr, body, r),
            Msg::Done(pr, done, r) => self.handle_done(pr, done, r),
            Msg::BranchDeleted(r) => {
                if let Err(e) = r {
                    self.status = format!("Error: {e}");
                }
            }
            Msg::UpdateAvailable(tag) => {
                self.set_update_hint(Some(tag));
            }
            Msg::OpenUpdate => self.open_update(),
            Msg::UpdateChecked(r) => self.handle_update_checked(r),
            Msg::UpdateInstalled(tag, r) => self.handle_update_installed(tag, r),
            Msg::OpenFeedback => self.open_feedback(),
            Msg::FeedbackSent(text, r) => self.handle_feedback_sent(text, r),
            Msg::Star => self.star(),
            Msg::StarChecked(on) => self.starred = on,
            Msg::StarSaved(r) => self.handle_star_saved(r),
            Msg::OpenSignIn => self.open_sign_in(),
            Msg::SignIn(id, step) => self.handle_sign_in(id, step),
            Msg::SignOut => self.sign_out(),
            Msg::ConfirmWorkflows(pr) => {
                let ids = self.runs_to_approve(&pr);
                if !ids.is_empty() {
                    self.status.clear();
                    self.confirm = Some((Confirm::Workflows(ids), pr));
                }
            }
            Msg::WorkflowsApproved(pr, n, r) => self.handle_workflows_approved(pr, n, r),
            Msg::Refetch(pr) => {
                self.entry(&pr.key()).detail_at = None;
                self.fetch_missing(&pr);
            }
            Msg::BinarySizes(key, head, r) => {
                let e = self.entry(&key);
                // A newer commit has its own request.
                if e.head != head {
                    return;
                }
                // A failure counts as an answer, so it isn't asked again for this commit.
                let sizes = Arc::new(r.unwrap_or_default());
                e.sizes = Some((head, sizes.clone()));
                if let Some(v) = self.open_view(&key) {
                    v.set_sizes(sizes);
                }
            }
            Msg::CopyTitle(pr) => {
                self.status = match sys::copy(&pr.title) {
                    Ok(()) => format!("✓ Copied PR #{} title", pr.number),
                    Err(e) => e,
                };
            }
            Msg::Sort(i) => {
                self.sort.pick(SortColumn::ALL[i]);
                sort_prs(&mut self.prs, self.sort);
                self.refilter();
            }
            Msg::RepoJump(i) => {
                self.filter.repo_filter_index = i;
                self.apply_filter();
            }
            Msg::Checkout(pr) => {
                self.checkout = Some(pr);
                self.quitting = true;
            }
        }
    }

    /// Whether anything on screen shows a spinner.
    fn busy(&self) -> bool {
        let view_busy = self.detail.as_ref().is_some_and(|v| {
            (v.loading && v.detail.is_none())
                || (v.diff_loading && v.diff.is_none())
                || v.picker.as_ref().is_some_and(|p| p.loading || p.stale)
        });
        let dialog_busy = match &self.dialog {
            Some(Dialog::Feedback(f)) => f.sending,
            Some(Dialog::Update) => {
                matches!(self.update, Update::Checking | Update::Installing(..))
            }
            Some(Dialog::SignIn(s)) => !matches!(s, SignIn::Prompt(_)),
            None => false,
        };
        self.loading
            || self.refreshing
            || dialog_busy
            || view_busy
            || self.preview.as_ref().is_some_and(|v| v.loading)
            || (self.merge.is_some() && self.merge_detail().is_none())
            || !self.merging.is_empty()
    }

    // --- list ---

    /// The PR that actions target: the open view's, else the one at the cursor.
    pub fn current_pr(&self) -> Option<&PR> {
        match &self.detail {
            Some(v) => Some(&v.pr),
            None => self.filtered.get(self.cursor),
        }
    }

    /// Filters again and moves to the top.
    pub fn apply_filter(&mut self) {
        self.filtered = self.filter.apply(&self.prs);
        self.cursor = 0;
    }

    /// Filters again after data changed, keeping the cursor on the same PR.
    pub fn refilter(&mut self) {
        let at = self.cursor;
        let selected = self.filtered.get(at).cloned();
        self.apply_filter();
        // On the first load results land out of order; following a row nobody
        // picked would carry the cursor to the bottom.
        if at == 0 && self.last_refresh.is_none() && !self.preview_on {
            return;
        }
        if let Some(pr) = selected {
            self.cursor = self
                .filtered
                .iter()
                .position(|p| p.same(&pr))
                // The PR left the list: stay on the row that took its place.
                .unwrap_or(at.min(self.filtered.len().saturating_sub(1)));
        }
    }

    /// Swaps updated rows in, adding new PRs.
    pub fn apply_rows(&mut self, rows: Vec<PR>) {
        let mut added = false;
        for u in rows {
            if let Some(v) = &mut self.detail
                && v.pr.same(&u)
            {
                v.pr = u.clone();
            }
            match self.prs.iter_mut().find(|p| p.same(&u)) {
                Some(p) => *p = u,
                None => {
                    self.prs.push(u);
                    added = true;
                }
            }
        }
        sort_prs(&mut self.prs, self.sort);
        if added {
            self.filter.sync_repo_list(&self.prs);
        }
        self.refilter();
        self.mark_dirty();
    }

    /// Saves the list once a burst of changes settles, not per response.
    fn mark_dirty(&mut self) {
        if self.demo {
            return;
        }
        self.prs_dirty = true;
        if !self.save_scheduled {
            self.save_scheduled = true;
            self.after(Duration::from_millis(500), Msg::SavePrs);
        }
    }

    pub fn row_kind(&self, pr: &PR) -> StatusKind {
        // A merge in flight outranks the review state.
        if !self.merging.is_empty() && self.merging.contains_key(&pr.key()) {
            return StatusKind::Merging;
        }
        status_kind(pr)
    }

    pub fn merging_text(&self) -> String {
        let spin = self.spinner_frame();
        match self.merging.len() {
            0 => String::new(),
            1 => {
                let n = self.merging.values().next().copied().unwrap_or_default();
                format!("{spin} Merging #{n}…")
            }
            n => format!("{spin} Merging {n} PRs…"),
        }
    }

    // --- refresh ---

    // Discovery lists every open PR with cheap fields; GitHub search gets 2-4x
    // slower once it also computes stats or review state. Full rows are then
    // fetched in batches, only for PRs that are new, partial or changed.
    pub fn start_refresh(&mut self) {
        if self.signed_out {
            return;
        }
        self.refresh_id += 1;
        self.refreshing = true;
        self.discovered.clear();
        self.discover_failed = false;
        self.pending_rows = 0;
        let id = self.refresh_id;
        if self.demo {
            self.pending_discover = 1;
            self.task(move || Some(Msg::Discovered(id, Ok(demo::stubs()))));
        } else {
            let shards = github::search_shards(&self.orgs, self.mine);
            self.pending_discover = shards.len();
            for q in shards {
                self.task(move || Some(Msg::Discovered(id, text_err(github::discover_shard(&q)))));
            }
        }
        self.spin();
    }

    /// Applies each search as it lands: new PRs appear at once as partial rows,
    /// and closed ones go only once every search is in.
    fn handle_discovered(&mut self, id: u64, result: Res<Vec<PrStub>>) {
        if id != self.refresh_id {
            return;
        }
        self.pending_discover -= 1;
        let stubs = result.unwrap_or_else(|e| {
            if !self.demo && needs_sign_in(&e) {
                self.lost_login();
            }
            if self.prs.is_empty() {
                self.err = Some(e);
            }
            self.discover_failed = true;
            Vec::new()
        });
        if !stubs.is_empty() {
            self.err = None;
        }

        let mut index: HashMap<String, usize> = self
            .prs
            .iter()
            .enumerate()
            .map(|(i, p)| (p.key(), i))
            .collect();
        let mut need = Vec::new();
        let mut added = false;
        for s in stubs {
            let stub = s.as_pr();
            let key = stub.key();
            self.discovered.insert(key.clone(), ());
            let Some(&i) = index.get(&key) else {
                index.insert(key, self.prs.len());
                self.prs.push(stub.clone());
                need.push(stub);
                added = true;
                continue;
            };
            let pr = &mut self.prs[i];
            if pr.partial
                || pr.updated_at != stub.updated_at
                || pr.head_ref_oid != stub.head_ref_oid
            {
                // Show the new title and branch now; stats and review state follow.
                pr.title = stub.title.clone();
                pr.head_ref_name = stub.head_ref_name.clone();
                pr.is_draft = stub.is_draft;
                need.push(stub);
            }
        }

        if self.pending_discover == 0 && !self.discover_failed {
            self.prs
                .retain(|pr| self.discovered.contains_key(&pr.key()));
        }
        if added {
            sort_prs(&mut self.prs, self.sort);
        }
        self.filter.sync_repo_list(&self.prs);
        self.refilter();
        if !self.prs.is_empty() {
            self.loading = false;
        }

        // Newest first: those are the likeliest to have changed.
        need.sort_by_key(|pr| std::cmp::Reverse(pr.number));
        for batch in need.chunks(github::PR_REFRESH_BATCH) {
            self.pending_rows += 1;
            self.fetch_rows(batch.to_vec(), Some(id));
        }
        self.maybe_finish_refresh();
    }

    pub fn fetch_rows(&mut self, prs: Vec<PR>, refresh: Option<u64>) {
        let demo = self.demo;
        self.task(move || {
            let rows = if demo {
                Ok(demo::rows(&prs))
            } else {
                text_err(github::fetch_pr_batch(&prs))
            };
            Some(Msg::Rows(refresh, rows))
        });
    }

    fn handle_rows(&mut self, id: Option<u64>, result: Res<Vec<PR>>) {
        let failed = result.as_ref().err().cloned();
        if let Ok(rows) = result {
            self.apply_rows(rows);
        }
        if id == Some(self.refresh_id) {
            if let Some(e) = failed {
                // Unfilled rows stay marked, so the next refresh asks for them again.
                self.discover_failed = true;
                self.status = format!("Error: {e}");
            }
            self.loading = false;
            self.pending_rows = self.pending_rows.saturating_sub(1);
            self.maybe_finish_refresh();
        }
    }

    fn maybe_finish_refresh(&mut self) {
        if self.pending_discover > 0 || self.pending_rows > 0 {
            return;
        }
        self.refreshing = false;
        self.loading = false;
        // Keep the list current while sup stays open.
        self.after(AUTO_REFRESH_EVERY, Msg::AutoRefresh(self.refresh_id));
        if self.discover_failed {
            return;
        }
        self.last_refresh = Some(Instant::now());
        // Closed PRs don't need their diffs in memory any more.
        let open = self.detail.as_ref().map(|v| v.pr.key());
        let listed: std::collections::HashSet<String> = self.prs.iter().map(PR::key).collect();
        self.cache.retain(|key, e| {
            e.detail_pending
                || e.patch_pending
                || e.parsing
                || listed.contains(key)
                || open.as_ref() == Some(key)
        });
        self.enqueue_warm();
        self.mark_dirty();
    }

    // --- cache and background loading ---

    pub fn entry(&mut self, key: &str) -> &mut Entry {
        self.cache.entry(key.to_string()).or_default()
    }

    /// Starts whichever fetches the cached entry needs, skipping ones in flight.
    pub fn fetch_missing(&mut self, pr: &PR) {
        let e = self.cache.entry(pr.key()).or_default();
        let detail = !e.detail_pending && !e.detail_fresh(pr);
        let patch = !e.patch_pending && !e.patch_fresh(pr);
        e.detail_pending |= detail;
        e.patch_pending |= patch;
        let demo = self.demo;
        if detail {
            let pr = pr.clone();
            self.task(move || Some(Msg::Detail(fetch_detail(&pr, demo))));
        }
        if patch {
            let pr = pr.clone();
            self.task(move || Some(Msg::Patch(fetch_patch(&pr, true, demo))));
        }
    }

    /// Loads everything a PR's view needs, cached copies first.
    pub fn load_pr(&mut self, pr: &PR) {
        let key = pr.key();
        let known = self.cache.contains_key(&key);
        self.fetch_missing(pr);
        self.ensure_parsed(&key);
        if !known && !self.demo {
            self.task(move || read_disk(&key, true).map(Msg::Disk));
        }
    }

    /// Refetches a PR's row, and its detail if it's on screen.
    fn reload_pr(&mut self, pr: &PR) {
        self.fetch_rows(vec![pr.clone()], None);
        let shown = |v: &Option<DetailView>| v.as_ref().is_some_and(|v| v.pr.same(pr));
        if shown(&self.detail) || shown(&self.preview) {
            self.entry(&pr.key()).detail_at = None;
            self.fetch_missing(pr);
        }
    }

    fn load_images(&mut self, detail: Option<&Arc<PrDetail>>, retry_failed: bool) {
        let Some(d) = detail else { return };
        let open = [&self.detail, &self.preview].into_iter().flatten();
        let mut open: Vec<_> = open.filter_map(|v| v.detail.clone()).collect();
        open.push(d.clone());
        images::free(&open, images::MEMORY);
        // One message per image, so each shows as soon as it's ready.
        for job in images::queue(d, retry_failed) {
            self.task(move || Some(Msg::Image(images::load(&job))));
        }
    }

    /// Parses and highlights a cached patch off the UI thread.
    fn ensure_parsed(&mut self, key: &str) {
        let e = self.entry(key);
        let Some(patch) = e.patch.clone() else { return };
        if e.files.is_some() || e.parsing {
            return;
        }
        e.parsing = true;
        let key = key.to_string();
        self.task(move || {
            let files = parse(&patch);
            Some(Msg::PatchParsed(key, patch, files))
        });
    }

    fn handle_parsed(&mut self, key: String, patch: Arc<str>, files: Arc<Vec<DiffFile>>) {
        let e = self.entry(&key);
        e.parsing = false;
        if e.patch.as_ref() != Some(&patch) {
            // A newer patch arrived while parsing; parse that one instead.
            return self.ensure_parsed(&key);
        }
        e.files = Some(files.clone());
        let pending = e.patch_pending;
        if let Some(v) = self.open_view(&key) {
            v.set_diff(files);
            v.diff_loading = pending;
        }
        self.load_binary_sizes(&key);
    }

    /// The open PR view, if it shows `key`.
    fn open_view(&mut self, key: &str) -> Option<&mut DetailView> {
        self.detail.as_mut().filter(|v| v.pr.key() == key)
    }

    /// Opens a PR on whatever is cached and revalidates what's stale.
    pub fn open_detail(&mut self, pr: PR) {
        let key = pr.key();
        self.load_pr(&pr);
        let mut v = DetailView::new(pr);
        v.width = self.width;
        let e = self.entry(&key);
        v.loading = e.detail_pending || !e.detail_fresh(&v.pr);
        v.diff_loading = e.patch_pending || !e.patch_fresh(&v.pr) || e.files.is_none();
        v.detail = e.detail.clone();
        v.diff = e.files.clone();
        if let Some((_, sizes)) = &e.sizes {
            v.sizes = sizes.clone();
        }
        let detail = e.detail.clone();
        if v.detail.is_some() || v.diff.is_some() {
            v.rebuild(self.width);
        }
        self.detail = Some(v);
        self.load_images(detail.as_ref(), false);
        self.load_binary_sizes(&key);
        self.spin();
    }

    /// Asks for the sizes of the open PR's binary files, once per head commit.
    fn load_binary_sizes(&mut self, key: &str) {
        let Some(v) = self.detail.as_ref().filter(|v| v.pr.key() == key) else {
            return;
        };
        let (pr, detail) = (v.pr.clone(), v.detail.clone());
        let e = self.entry(key);
        let (Some(files), Some(detail)) = (&e.files, detail) else {
            return;
        };
        let files: Vec<_> = files
            .iter()
            .filter(|f| f.binary)
            .map(|f| {
                (
                    f.path().to_string(),
                    f.old_path.clone(),
                    f.new_path.clone(),
                    f.status.clone(),
                )
            })
            .collect();
        let known = e.sizes.as_ref().is_some_and(|(head, _)| *head == e.head);
        if files.is_empty() || known || e.head.is_empty() {
            return;
        }
        // Empty until the answer comes; marks the request as made.
        e.sizes = Some((e.head.clone(), Arc::default()));
        let (base, head) = (detail.base_ref_name.clone(), e.head.clone());
        let (demo, key) = (self.demo, key.to_string());
        self.task(move || {
            let r = if demo {
                Ok(demo::binary_sizes(&files))
            } else {
                text_err(github::fetch_binary_file_sizes(&pr, &base, &head, &files))
            };
            Some(Msg::BinarySizes(key, head, r))
        });
    }

    /// A rest timer the cursor has since left behind: nothing to do, or to redraw.
    pub fn is_superseded(&self, msg: &Msg) -> bool {
        matches!(msg, Msg::Hover(seq, _) if *seq != self.hover_seq || self.detail.is_some())
    }

    /// Prefetches the cursor's PR once it rests there briefly.
    pub fn schedule_prefetch(&mut self) {
        let Some(pr) = self.current_pr().cloned() else {
            return;
        };
        self.hover_seq += 1;
        self.after(HOVER_DELAY, Msg::Hover(self.hover_seq, pr));
    }

    fn handle_hover(&mut self, seq: u64, pr: PR) {
        if seq != self.hover_seq || self.detail.is_some() {
            return;
        }
        self.load_pr(&pr);
        if self.preview_active() {
            let d = self.entry(&pr.key()).detail.clone();
            self.load_images(d.as_ref(), false);
            self.spin();
        }
    }

    /// Stores a fetched detail. Background warming passes `want_images: false`,
    /// so it doesn't download pictures nobody is looking at.
    fn handle_detail(&mut self, f: Fetched<DetailData>, want_images: bool) {
        let demo = self.demo;
        let e = self.entry(&f.key);
        e.detail_pending = false;
        let data = match f.result {
            Ok(d) => d,
            Err(err) => {
                for v in [&mut self.detail, &mut self.preview].into_iter().flatten() {
                    if v.pr.key() == f.key {
                        v.loading = false;
                        v.err = Some(err.clone());
                    }
                }
                if let Some(m) = self.merge.as_mut().filter(|m| m.pr.key() == f.key) {
                    m.err = Some(err);
                }
                return;
            }
        };
        let changed = data.fp != e.fp || e.detail.is_none();
        let now = Utc::now();
        e.detail = Some(data.detail.clone());
        e.fp = data.fp;
        e.detail_at = Some(now);
        if changed && !demo {
            save_to_disk(f.key.clone(), Some((data.raw, now)), None);
        }
        if let Some(v) = self.open_view(&f.key) {
            v.loading = false;
            v.err = None;
            if changed || v.detail.is_none() {
                v.apply_detail(data.detail.clone());
            }
        }
        if want_images {
            // Fresh signed URLs, so failed downloads are worth another try.
            self.load_images(Some(&data.detail), true);
        }
        self.load_binary_sizes(&f.key);
    }

    fn handle_patch(&mut self, f: Fetched<PatchData>) {
        let demo = self.demo;
        let e = self.entry(&f.key);
        e.patch_pending = false;
        let data = match f.result {
            Ok(d) => d,
            Err(err) => {
                if let Some(v) = self.open_view(&f.key) {
                    v.diff_err = Some(err);
                    v.diff_loading = false;
                }
                return;
            }
        };
        let changed = e.patch.as_ref() != Some(&data.patch);
        let new_head = e.head != data.head;
        e.patch = Some(data.patch.clone());
        e.head = data.head.clone();
        if data.files.is_some() {
            e.files = data.files;
        } else if changed {
            e.files = None; // parsed again on demand
        }
        let files = e.files.clone();
        if (changed || new_head) && !demo {
            save_to_disk(f.key.clone(), None, Some((data.patch, data.head)));
        }
        let Some(v) = self.open_view(&f.key) else {
            return;
        };
        v.diff_err = None;
        match files {
            None => self.ensure_parsed(&f.key),
            Some(files) => {
                v.diff_loading = false;
                if changed || v.diff.is_none() {
                    v.set_diff(files);
                }
            }
        }
        self.load_binary_sizes(&f.key);
    }

    /// Fills gaps from disk; anything from the network always wins.
    fn handle_disk(&mut self, d: DiskData, want_images: bool) {
        let e = self.cache.entry(d.key.clone()).or_default();
        if e.detail.is_none()
            && let Some(detail) = d.cache.detail
        {
            e.detail = Some(detail);
            e.fp = d.cache.fp;
            e.detail_at = d.cache.detail_at;
        }
        if e.patch.is_none()
            && let Some(p) = d.patch
        {
            e.patch = Some(p.patch);
            e.head = p.head;
            e.files = p.files;
        }
        let (detail, files) = (e.detail.clone(), e.files.clone());
        if want_images {
            // Old signed URLs have likely expired, but the images may be on disk too.
            self.load_images(detail.as_ref(), false);
        }
        let stale = {
            let e = &self.cache[&d.key];
            move |pr: &PR| e.patch_pending || !e.patch_fresh(pr)
        };
        let Some(v) = self.detail.as_mut().filter(|v| v.pr.key() == d.key) else {
            return;
        };
        if v.detail.is_none()
            && let Some(detail) = detail
        {
            v.apply_detail(detail);
        }
        if v.diff.is_none() {
            match files {
                Some(files) => {
                    v.diff_loading = stale(&v.pr);
                    v.set_diff(files);
                }
                None => self.ensure_parsed(&d.key),
            }
        }
        self.load_binary_sizes(&d.key);
    }

    /// Queues every PR for background loading, nearest the cursor first.
    fn enqueue_warm(&mut self) {
        if self.demo {
            return;
        }
        self.warm_queue =
            cache::build_warm_queue(&self.prs, &self.filtered, self.cursor, usize::MAX);
        self.pump_warm();
    }

    fn pump_warm(&mut self) {
        while self.warm_in_flight < WARM_CONCURRENCY {
            let Some(pr) = self.warm_queue.pop_front() else {
                return;
            };
            let known = self.cache.get(&pr.key());
            let mut have = Held::default();
            if let Some(e) = known {
                if e.detail_pending || e.patch_pending {
                    continue;
                }
                have = Held {
                    updated: e.detail.as_ref().and_then(|d| d.updated_at),
                    head: e.head.clone(),
                };
                if have.needs(&pr) == (false, false) {
                    continue;
                }
            }
            let in_memory = known.is_some();
            // Mark both in flight so hovering or opening waits for this instead of refetching.
            let e = self.entry(&pr.key());
            e.detail_pending = true;
            e.patch_pending = true;
            self.warm_in_flight += 1;
            self.task(move || Some(Msg::Warm(Box::new(warm(pr, have, in_memory)))));
        }
    }

    fn handle_warm(&mut self, w: WarmDone) {
        self.warm_in_flight -= 1;
        let key = w.pr.key();
        let open = self.open_view(&key).is_some();
        let e = self.entry(&key);
        e.detail_pending = false;
        e.patch_pending = false;
        if let Some(d) = w.disk {
            self.handle_disk(d, open);
        }
        if let Some(f) = w.detail {
            self.handle_detail(f, open);
        }
        if let Some(f) = w.patch {
            self.handle_patch(f);
        }
        if let Some(v) = self.open_view(&key) {
            // The view may have opened or been refreshed mid-warm and be waiting on these.
            let pr = v.pr.clone();
            self.ensure_parsed(&key);
            self.fetch_missing(&pr);
            let e = self.entry(&key);
            let (detail, diff) = (e.detail_pending, e.patch_pending || e.parsing);
            if let Some(v) = self.open_view(&key) {
                v.loading = detail;
                v.diff_loading = diff;
            }
        }
        self.pump_warm();
    }

    // --- actions ---

    pub fn submit_review(&mut self, action: &'static str, pr: PR, body: String) {
        // Say so now; an error replaces this if GitHub rejects it.
        let verb = match action {
            "approve" => "Approved",
            "request-changes" => "Requested changes on",
            _ => "Commented on",
        };
        self.status = format!("✓ {verb} PR #{}", pr.number);
        let demo = self.demo;
        self.write(move || {
            let r = if demo {
                demo::record(&pr, action);
                Ok(())
            } else {
                text_err(github::submit_review(action, &pr, &body))
            };
            Msg::Reviewed(action, pr, body, r)
        });
    }

    fn handle_reviewed(&mut self, action: &'static str, pr: PR, body: String, r: Res<()>) {
        if let Err(e) = r {
            self.status = format!("Error: {e}");
            if !body.is_empty() {
                // Back into the editor's draft, and on disk in case sup closes.
                self.drafts
                    .entry(CommentDialog::draft_key(action, &pr))
                    .or_insert_with(|| body.clone());
                let path = github::cache_dir().join("last-review.md");
                if write_private(&path, &body).is_ok() {
                    self.status
                        .push_str(&format!(" · your text is saved in {}", path.display()));
                }
            }
            return;
        }
        self.reload_pr(&pr);
    }

    pub fn close_pr(&mut self, pr: PR) {
        let demo = self.demo;
        self.write(move || {
            let r = if demo {
                demo::record(&pr, "closed");
                Ok(())
            } else {
                text_err(github::close_pr(&pr))
            };
            Msg::Done(pr, Done::Closed, r)
        });
    }

    /// Held workflow runs on a PR that the user may approve; none while that's in flight.
    pub fn runs_to_approve(&self, pr: &PR) -> Vec<i64> {
        let key = pr.key();
        if self.approving.contains(&key) {
            return Vec::new();
        }
        let detail = self.cache.get(&key).and_then(|e| e.detail.as_ref());
        detail.map_or(Vec::new(), |d| d.runs_awaiting_approval())
    }

    pub fn approve_workflows(&mut self, pr: PR, ids: Vec<i64>) {
        self.approving.insert(pr.key());
        let demo = self.demo;
        self.write(move || {
            let r = if demo {
                demo::approve_workflows(&pr);
                Ok(())
            } else {
                text_err(github::approve_workflow_runs(&pr, &ids))
            };
            Msg::WorkflowsApproved(pr, ids.len(), r)
        });
    }

    fn handle_workflows_approved(&mut self, pr: PR, n: usize, r: Res<()>) {
        let key = pr.key();
        self.approving.remove(&key);
        match r {
            Err(e) => self.status = format!("Error: {e}"),
            Ok(()) => {
                self.status = match n {
                    1 => format!("✓ Approved workflow on #{}", pr.number),
                    _ => format!("✓ Approved {n} workflows on #{}", pr.number),
                };
                let e = self.entry(&key);
                if let Some(d) = &mut e.detail {
                    Arc::make_mut(d).queue_approved_runs();
                    let d = d.clone();
                    // No fetch matches this version, so the next one replaces it.
                    e.fp = 0;
                    if let Some(v) = self.open_view(&key) {
                        v.apply_detail(d);
                    }
                }
            }
        }
        // GitHub takes a moment to queue the approved runs.
        self.after(Duration::from_secs(2), Msg::Refetch(pr));
    }

    pub fn set_draft(&mut self, pr: PR, draft: bool) {
        let demo = self.demo;
        self.write(move || {
            let r = if demo {
                demo::record(&pr, if draft { "draft" } else { "ready" });
                Ok(())
            } else {
                text_err(github::set_draft(&pr, draft))
            };
            Msg::Done(pr, Done::Draft(draft), r)
        });
    }

    fn handle_done(&mut self, pr: PR, done: Done, r: Res<()>) {
        let key = pr.key();
        let n = pr.number;
        if matches!(done, Done::Merged { .. }) {
            self.merging.remove(&key);
        }
        if let Err(e) = r {
            self.status = format!("Error on #{n}: {e}");
            return;
        }
        match done {
            Done::Draft(draft) => {
                self.status = if draft {
                    format!("✓ Converted #{n} to draft")
                } else {
                    format!("✓ Marked #{n} ready for review")
                };
                if let Some(p) = self.prs.iter_mut().find(|p| p.key() == key) {
                    p.is_draft = draft;
                }
                if let Some(v) = self.open_view(&key) {
                    v.pr.is_draft = draft;
                }
                sort_prs(&mut self.prs, self.sort);
            }
            Done::Merged {
                method,
                auto,
                outcome,
            } if auto || outcome.queued => {
                self.status = if outcome.queued {
                    format!("✓ Added #{n} to the merge queue")
                } else {
                    format!("✓ Auto-merge enabled for #{n} ({})", method.to_lowercase())
                };
                // Keeps the row [Merging] until GitHub merges it.
                if let Some(p) = self.prs.iter_mut().find(|p| p.key() == key) {
                    if outcome.queued {
                        p.is_in_merge_queue = true;
                    } else {
                        p.auto_merge_request = Some(serde_json::json!({}));
                    }
                }
            }
            gone => {
                self.status = format!("✓ Closed #{n}");
                if let Done::Merged {
                    method, outcome, ..
                } = gone
                {
                    self.status = format!("✓ Merged #{n} ({})", method.to_lowercase());
                    if let Some(branch) = outcome.delete_ref {
                        // A separate request, so the merge reports without waiting on it.
                        let pr = pr.clone();
                        self.write(move || {
                            Msg::BranchDeleted(text_err(github::delete_branch(&pr, &branch)))
                        });
                    }
                }
                // The list only shows open PRs; drop it now, not at the next refresh.
                self.prs.retain(|p| p.key() != key);
                self.filter.sync_repo_list(&self.prs);
            }
        }
        self.refilter();
        self.mark_dirty();
        let Some(v) = self.open_view(&key) else {
            return;
        };
        v.loading = true;
        let pr = v.pr.clone();
        self.entry(&key).detail_at = None;
        self.fetch_missing(&pr);
        self.spin();
    }

    pub fn fetch_people(&mut self, pr: PR) {
        let demo = self.demo;
        self.task(move || {
            let result = if demo {
                Ok(demo::people())
            } else {
                let r = text_err(github::fetch_reviewer_candidates(&pr));
                if let Ok(people) = &r {
                    cache::save_cached_people(&pr.repository.owner.login, people);
                }
                r
            };
            Some(Msg::People(Fetched {
                key: pr.key(),
                result,
            }))
        });
    }

    fn handle_people(&mut self, f: Fetched<Vec<ReviewerCandidate>>) {
        let detail = self.cache.get(&f.key).and_then(|e| e.detail.clone());
        if let Some(c) = &mut self.comment
            && c.pr.key() == f.key
            && let Ok(people) = &f.result
        {
            c.set_people(people.clone(), detail.as_deref(), &self.current_user);
        }
        if let Some(v) = self.open_view(&f.key) {
            let author = v.pr.author_login().to_string();
            let reviewed = picker::latest_review_states(v.detail.as_deref());
            if let Some(p) = &mut v.picker {
                match f.result {
                    Ok(people) => p.set_candidates(people, &author, &reviewed),
                    Err(e) => {
                        p.loading = false;
                        p.stale = false;
                        p.err = Some(e);
                    }
                }
            }
        }
    }

    pub fn save_reviewers(&mut self, pr: PR, add: Vec<String>, remove: Vec<String>) {
        let demo = self.demo;
        self.write(move || {
            let r = if demo {
                demo::record_reviewers(&pr, &add, &remove);
                Ok(())
            } else {
                text_err(github::save_reviewers(&pr, &add, &remove))
            };
            Msg::ReviewersSaved(pr, r)
        });
    }

    /// People to offer before the fetch answers.
    pub fn cached_people(&self, owner: &str) -> Vec<ReviewerCandidate> {
        if self.demo {
            return demo::people();
        }
        cache::load_cached_people(owner)
    }

    pub fn open_picker(&mut self) {
        let Some(v) = &self.detail else { return };
        let pr = v.pr.clone();
        let cached = self.cached_people(&pr.repository.owner.login);
        if let Some(v) = &mut self.detail {
            v.picker = Some(ReviewerPicker::new(&v.pr, v.detail.as_deref(), cached));
        }
        self.status.clear();
        self.fetch_people(pr);
        self.spin();
    }

    pub fn refresh_open_pr(&mut self) {
        if self.signed_out {
            return self.open_sign_in();
        }
        let Some(v) = &mut self.detail else { return };
        v.loading = true;
        v.diff_loading = true;
        let pr = v.pr.clone();
        let e = self.entry(&pr.key());
        e.detail_at = None;
        e.head.clear();
        self.fetch_missing(&pr);
        self.fetch_rows(vec![pr], None);
        self.spin();
    }

    pub fn open_gallery(&mut self) {
        let Some(v) = &self.detail else { return };
        match Gallery::new(v.detail.as_deref()) {
            Some(g) => {
                self.gallery = Some(g);
                self.load_gallery();
            }
            None => self.status = "No images in this PR".into(),
        }
    }

    /// Fetches the gallery's current and next image at full size.
    pub fn load_gallery(&mut self) {
        let jobs = self.gallery.as_ref().map(Gallery::jobs).unwrap_or_default();
        for job in jobs {
            self.task(move || Some(Msg::Image(images::load(&job))));
        }
    }

    // --- preview pane ---

    /// Whether the list is split, with the cursor's PR on the right.
    pub fn preview_active(&self) -> bool {
        self.preview_on && self.detail.is_none() && self.width >= 100
    }

    pub fn preview_list_width(&self) -> usize {
        (self.width * 2 / 5).clamp(40, 70)
    }

    /// Points the preview at the cursor's PR and picks up newly loaded data.
    fn sync_preview(&mut self) {
        if !self.preview_active() {
            // Kept while a PR is open over it, so closing that returns to the same spot.
            if !self.preview_on {
                self.preview = None;
            }
            return;
        }
        let Some(pr) = self.filtered.get(self.cursor) else {
            self.preview = None;
            return;
        };
        let w = (self.width - self.preview_list_width() - 1).max(40);
        let mut v = match self.preview.take() {
            Some(v) if v.pr.same(pr) => v,
            _ => DetailView::new(pr.clone()),
        };
        v.pr = pr.clone();
        v.tab = Tab::Conversation;
        let cached = self.cache.get(&pr.key()).and_then(|e| e.detail.clone());
        if v.width != w {
            v.rebuild(w);
        }
        if let Some(d) = cached
            && !v.detail.as_ref().is_some_and(|old| Arc::ptr_eq(old, &d))
        {
            v.apply_detail(d);
        }
        v.loading = v.detail.is_none() && v.err.is_none();
        v.ensure();
        v.clamp_scroll(self.height);
        self.preview = Some(v);
    }

    /// The footer's quiet refresh status.
    pub fn freshness(&self) -> String {
        match self.last_refresh.map(|t| t.elapsed()) {
            None => String::new(),
            Some(d) if d < Duration::from_secs(60) => "✓ up to date".into(),
            Some(d) => format!("updated {}", rel_time(Some(Utc::now() - d))),
        }
    }
}

/// What the cache already holds for a PR about to be warmed.
#[derive(Default)]
struct Held {
    updated: Option<DateTime<Utc>>,
    head: String,
}

impl Held {
    /// Whether the detail and the patch need fetching.
    fn needs(&self, pr: &PR) -> (bool, bool) {
        (
            self.updated.is_none() || self.updated != pr.updated_at,
            self.head.is_empty() || self.head != pr.head_ref_oid,
        )
    }
}

fn warm(pr: PR, mut have: Held, in_memory: bool) -> WarmDone {
    let key = pr.key();
    let disk = if in_memory {
        None
    } else {
        read_disk(&key, false)
    };
    if let Some(d) = &disk {
        have.updated = d.cache.detail.as_ref().and_then(|d| d.updated_at);
        have.head = d.patch.as_ref().map_or(String::new(), |p| p.head.clone());
    }
    let (want_detail, want_patch) = have.needs(&pr);
    let (detail, patch) = std::thread::scope(|s| {
        let detail = want_detail.then(|| s.spawn(|| fetch_detail(&pr, false)));
        let patch = want_patch.then(|| fetch_patch(&pr, false, false));
        (detail.and_then(|h| h.join().ok()), patch)
    });
    WarmDone {
        pr,
        disk,
        detail,
        patch,
    }
}

fn fetch_detail(pr: &PR, demo: bool) -> Fetched<DetailData> {
    let result = if demo {
        demo::detail(pr)
            .ok_or_else(|| "PR not found".to_string())
            .and_then(|d| {
                let raw = serde_json::to_vec(&d).map_err(|e| e.to_string())?;
                Ok((d, raw))
            })
    } else {
        text_err(github::fetch_pr_detail(pr))
    };
    Fetched {
        key: pr.key(),
        result: result.map(|(d, raw)| DetailData {
            detail: Arc::new(d),
            fp: cache::detail_fingerprint(&raw),
            raw: raw.into(),
        }),
    }
}

fn fetch_patch(pr: &PR, parsed: bool, demo: bool) -> Fetched<PatchData> {
    let patch = if demo {
        Ok(demo::patch(pr))
    } else {
        text_err(github::fetch_pr_patch(pr))
    };
    Fetched {
        key: pr.key(),
        result: patch.map(|p| PatchData {
            files: parsed.then(|| parse(&p)),
            patch: p.into(),
            head: pr.head_ref_oid.clone(),
        }),
    }
}

pub fn parse(patch: &str) -> Arc<Vec<DiffFile>> {
    let mut files = parse_unified_diff(patch);
    highlight::highlight_files(&mut files, theme::theme().code);
    Arc::new(files)
}

/// Reads a cached PR. Parsing the patch is the costly part, so warming skips it.
fn read_disk(key: &str, parsed: bool) -> Option<DiskData> {
    let cache = cache::read_pr_disk_cache(key)?;
    let patch = cache::read_pr_disk_patch(key)
        .filter(|(_, head, _)| !head.is_empty())
        .map(|(patch, head, _)| PatchData {
            files: parsed.then(|| parse(&patch)),
            patch: patch.into(),
            head,
        });
    Some(DiskData {
        key: key.to_string(),
        cache,
        patch,
    })
}

type DetailWrite = (Arc<[u8]>, DateTime<Utc>);
type PatchWrite = (Arc<str>, String);

/// Hands a write to one background thread, which keeps them in order and off
/// the UI thread; patches can be megabytes.
fn save_to_disk(key: String, detail: Option<DetailWrite>, patch: Option<PatchWrite>) {
    type Write = (String, Option<DetailWrite>, Option<PatchWrite>);
    static WRITER: OnceLock<mpsc::Sender<Write>> = OnceLock::new();
    let tx = WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Write>();
        std::thread::spawn(move || {
            for (key, detail, patch) in rx {
                cache::update_pr_disk_cache(
                    &key,
                    detail.as_ref().map(|(raw, _)| &raw[..]),
                    detail.as_ref().map(|&(_, at)| at),
                    patch.as_ref().map(|(p, _)| &p[..]),
                    patch.as_ref().map(|(_, head)| head.as_str()),
                );
            }
        });
        tx
    });
    let _ = tx.send((key, detail, patch));
}

pub fn write_private(path: &PathBuf, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::remove_file(path);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(text.as_bytes())
}

pub fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

/// "5m ago", or the date once it's a month old.
pub fn rel_time(t: Option<DateTime<Utc>>) -> String {
    let Some(t) = t else { return String::new() };
    let d = Utc::now() - t;
    match d.num_minutes() {
        ..1 => "just now".into(),
        m @ 1..60 => format!("{m}m ago"),
        m @ 60..1440 => format!("{}h ago", m / 60),
        m if m < 30 * 1440 => format!("{}d ago", m / 1440),
        _ => t
            .with_timezone(&chrono::Local)
            .format("%b %-d, %Y")
            .to_string(),
    }
}

/// "1 review", "3 reviews".
pub fn plural(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// 12345 as "12,345".
pub fn commas(n: i64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Cuts plain text to `max` cells with no ellipsis.
pub fn clip(s: &str, max: usize) -> String {
    ansi::truncate(s, max, "")
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
