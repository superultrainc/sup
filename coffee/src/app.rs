//! App state, the root view, and `Act`: everything a click, key or menu item can do.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use coffee::*;

use crate::cache::{PrCacheEntry, load_cached_meta, load_cached_prs, prune_disk_caches};
use crate::diff::DiffState;
use crate::diffparse::DiffFile;
use crate::filter::FilterState;
use crate::fonts::FontTarget;
use crate::github::{FileByteSizes, RepoLabel};
use crate::images::{ImageJob, ImageState};
use crate::modals::{FeedbackState, Modal};
use crate::model::{PR, PrDetail};
use crate::open_in::OpenIn;
use crate::piece::Piece;
use crate::sort::{SortColumn, SortState, sort_prs};
use crate::theme::{Theme, current_material, current_theme};
use crate::url_handler::GithubLink;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PrTab {
    Conversation,
    Files,
    Commits,
    Checks,
}

impl PrTab {
    pub const ALL: [PrTab; 4] = [Self::Conversation, Self::Files, Self::Commits, Self::Checks];

    pub fn step(self, by: usize) -> Self {
        Self::ALL[(self as usize + by) % 4]
    }
    pub fn from_digit(d: &str) -> Option<Self> {
        let n: usize = d.parse().ok()?;
        Self::ALL.get(n.checked_sub(1)?).copied()
    }
    pub fn label(self) -> &'static str {
        ["Conversation", "Files changed", "Commits", "Checks"][self as usize]
    }
    pub fn from_name(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "files" | "diff" => Self::Files,
            "commits" => Self::Commits,
            "checks" => Self::Checks,
            _ => Self::Conversation,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirm {
    Approve,
    Draft,
    Ready,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Write {
    Comment,
    RequestChanges,
}

#[derive(Clone, Debug)]
pub enum Act {
    Url(String),
    Copy(String, &'static str),
    Image(String),
    // The list
    Select(usize),
    OpenRow(usize),
    OpenPr(PrTab),
    ClosePr,
    TogglePreview,
    ShowAll,
    ToggleMyPrs,
    ToggleMyReviews,
    CycleStatus(isize),
    CycleRepo(isize),
    JumpRepo(Option<usize>),
    ClearFilters,
    SortBy(SortColumn),
    Search,
    Refresh,
    // An open PR
    Tab(PrTab),
    Reload,
    Gallery,
    GalleryStep(isize),
    CloseGallery,
    CycleLayout,
    SetSplit(bool),
    ToggleWrap,
    ToggleFile(usize),
    JumpFile(usize),
    StepFile(isize),
    StepThread(isize),
    ToggleThread(String),
    /// Opens or closes a `details`.
    Flip(String),
    SendReply(String),
    Resolve(String, bool),
    // What can be done to a PR
    Merge,
    MergeMenu,
    MergeWith(&'static str),
    Ask(Confirm),
    ToggleDraft,
    Write(Write),
    EditReviewers,
    EditLabels,
    ApproveRuns,
    Checkout,
    OpenIn(Option<OpenIn>),
    OpenInMenu,
    Browser,
    BrowserAll,
    CopyLink,
    // Modals
    Palette,
    Help,
    Themes,
    Fonts(FontTarget),
    Feedback,
    Extension,
    CloseModal,
    Submit,
    Pick(usize),
    ToggleBranchDelete,
    ToggleAuto,
    ToggleAdmin,
    Mention(String),
    Category(usize),
    SetTheme(&'static str),
    SetMaterial(&'static str),
    RevealExtension,
    ToggleClaudeRule,
    /// A step of the browser setup: `url`, `path`, `store` or `try`.
    Setup(&'static str),
    // The app
    RestoreBrowser,
    Star,
    Releases,
    SignIn,
    CancelSignIn,
    SignOut,
    Quit,
}

#[derive(Debug, Default)]
pub struct ThreadUi {
    /// `None` until clicked: resolved threads start collapsed, the rest open.
    pub collapsed: Option<bool>,
    pub reply: String,
    pub sending: bool,
    pub resolving: bool,
}

pub struct Gallery {
    pub images: Vec<(String, String)>,
    pub index: usize,
}

pub struct Search {
    pub typing: bool,
    pub text: String,
    pub hits: Vec<usize>,
    pub at: usize,
    /// The layout `hits` are rows of.
    pub laid: String,
}

pub struct Detail {
    pub pr: PR,
    pub detail: Option<Arc<PrDetail>>,
    pub loading: bool,
    pub err: Option<String>,
    pub tab: PrTab,
    pub diff: DiffState,
    pub gallery: Option<Gallery>,
    pub search: Option<Search>,
}

pub enum SignIn {
    Requesting,
    Waiting { code: String, uri: String },
    Failed(String),
}

/// Laid-out content of a scroller, rebuilt when what it was built from changes.
#[derive(Default)]
pub struct Laid {
    pub key: String,
    pub pieces: Vec<Piece>,
}

#[derive(Clone, Default)]
pub struct Launch {
    pub demo: bool,
    pub mine: bool,
    pub filter: Option<String>,
    pub sort: Option<SortColumn>,
    pub pr: Option<PR>,
    pub pr_number: Option<i64>,
    pub tab: Option<PrTab>,
    pub preview: bool,
    pub modal: Option<String>,
}

pub struct SupApp {
    pub demo: bool,
    pub mine: bool,
    pub orgs: Vec<String>,
    pub user: String,
    pub prs: Vec<PR>,
    pub filtered: Vec<PR>,
    pub cursor: usize,
    pub filter: FilterState,
    pub sort: SortState,
    pub loading: bool,
    pub refreshing: bool,
    pub refresh_id: u64,
    pub last_refresh: Option<Instant>,
    pub error: Option<String>,
    pub status: Option<String>,
    pub preview: bool,
    /// The preview pane's width once it was dragged.
    pub preview_w: Option<f32>,
    pub detail: Option<Detail>,
    pub detail_open: bool,
    pub details: Lru<Arc<PrDetail>>,
    pub patches: Lru<Arc<Vec<DiffFile>>>,
    pub pr_cache: HashMap<String, PrCacheEntry>,
    pub images: HashMap<String, ImageState>,
    pub image_queue: VecDeque<ImageJob>,
    pub images_loading: usize,
    /// Changes whenever something laid out from images has to be laid out again.
    /// Counts what changes a body's layout: a picture loading, a `details` opening.
    pub image_gen: u64,
    pub flipped: HashSet<String>,
    pub player: Option<Entity<crate::player::Player>>,
    pub painter: Option<crate::webkit::Painter>,
    /// SVGs it is still drawing, and how many it has been given.
    pub painting: (usize, usize),
    pub binary_sizes: HashMap<String, HashMap<String, FileByteSizes>>,
    pub binary_sizes_pending: HashSet<String>,
    pub threads: HashMap<String, ThreadUi>,
    /// Changes whenever a thread's own state does.
    pub thread_gen: u64,
    pub merging: HashSet<String>,
    pub approving: HashSet<String>,
    pub opening_in: HashSet<String>,
    pub labels: HashMap<String, Vec<RepoLabel>>,
    pub labels_fetched: HashSet<String>,
    pub modal: Option<Modal>,
    pub drafts: HashMap<String, String>,
    pub feedback_draft: Option<FeedbackState>,
    pub sign_in: Option<SignIn>,
    pub sign_in_id: u64,
    pub starred: bool,
    pub warm_queue: VecDeque<PR>,
    pub warm_in_flight: usize,
    pub warm_done: usize,
    pub warm_total: usize,
    pub prs_save_scheduled: bool,
    pub hover_seq: u64,
    pub active: bool,
    pub refresh_timer: Option<Timer>,
    /// The Files tab's tree.
    pub tree: Option<Entity<crate::tree::Tree>>,
    pub conv: Laid,
    pub preview_conv: Laid,
    pub tab_rows: Laid,
}

/// The few most recently used values, by PR key.
pub struct Lru<T> {
    map: HashMap<String, T>,
    order: VecDeque<String>,
    max: usize,
}

impl<T> Lru<T> {
    pub fn new(max: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            max,
        }
    }
    pub fn get(&self, key: &str) -> Option<&T> {
        self.map.get(key)
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut T> {
        self.map.get_mut(key)
    }
    pub fn contains(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }
    pub fn touch(&mut self, key: &str) {
        if let Some(i) = self.order.iter().position(|k| k == key) {
            let k = self.order.remove(i).unwrap();
            self.order.push_back(k);
        }
    }
    pub fn insert(&mut self, key: String, value: T) {
        if self.map.insert(key.clone(), value).is_some() {
            return self.touch(&key);
        }
        self.order.push_back(key);
        while self.order.len() > self.max {
            let old = self.order.pop_front().unwrap();
            self.map.remove(&old);
        }
    }
    pub fn remove(&mut self, key: &str) {
        self.map.remove(key);
        self.order.retain(|k| k != key);
    }
    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

pub const CLOCK: Duration = Duration::from_secs(60);

impl SupApp {
    pub fn new(cfg: &Launch) -> Self {
        let meta = load_cached_meta().unwrap_or_default();
        let mut orgs = meta.orgs;
        if let Ok(o) = std::env::var("SUP_ORG") {
            let o: Vec<String> = o
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !o.is_empty() {
                orgs = o;
            }
        }
        let mut prs = if cfg.demo {
            crate::demo::demo_prs()
        } else {
            load_cached_prs().unwrap_or_default()
        };
        let mut sort = SortState::default();
        if let Some(col) = cfg.sort {
            sort.pick(col);
        }
        sort_prs(&mut prs, sort);
        let mut filter = FilterState::new(&prs);
        if let Some(f) = &cfg.filter {
            filter.filter_text = f.clone();
        }
        let user = if cfg.demo {
            "maxhumber".to_string()
        } else {
            meta.current_user
        };
        let loading = prs.is_empty();
        let mut app = Self {
            demo: cfg.demo,
            mine: cfg.mine,
            orgs,
            user,
            prs,
            filtered: Vec::new(),
            cursor: 0,
            filter,
            sort,
            loading,
            refreshing: false,
            refresh_id: 0,
            last_refresh: None,
            error: None,
            status: None,
            preview: cfg.preview,
            preview_w: crate::list::load_preview_width(),
            detail: None,
            detail_open: false,
            details: Lru::new(12),
            patches: Lru::new(4),
            pr_cache: HashMap::new(),
            images: HashMap::new(),
            image_queue: VecDeque::new(),
            images_loading: 0,
            image_gen: 0,
            flipped: HashSet::new(),
            player: None,
            painter: None,
            painting: (0, 0),
            binary_sizes: HashMap::new(),
            binary_sizes_pending: HashSet::new(),
            threads: HashMap::new(),
            thread_gen: 0,
            merging: HashSet::new(),
            approving: HashSet::new(),
            opening_in: HashSet::new(),
            labels: HashMap::new(),
            labels_fetched: HashSet::new(),
            modal: None,
            drafts: HashMap::new(),
            feedback_draft: None,
            sign_in: None,
            sign_in_id: 0,
            starred: false,
            warm_queue: VecDeque::new(),
            warm_in_flight: 0,
            warm_done: 0,
            warm_total: 0,
            prs_save_scheduled: false,
            hover_seq: 0,
            active: true,
            refresh_timer: None,
            tree: None,
            conv: Laid::default(),
            preview_conv: Laid::default(),
            tab_rows: Laid::default(),
        };
        app.filtered = app.filter.apply(&app.prs);
        app
    }

    /// Runs once the window exists: loads, timers, and what the launch asked to open.
    pub fn start(&mut self, cfg: Launch, cx: &mut Cx) {
        cx.default_focus("root");
        let me = cx.entity::<Self>();
        cx.every(CLOCK, &me, |_, _| {}).detach();
        cx.on_activate(&me, |this, cx| this.set_active(true, cx));
        cx.on_deactivate(&me, |this, cx| this.set_active(false, cx));
        if !self.demo {
            self.start_refresh(cx);
            std::thread::spawn(prune_disk_caches);
        }
        let tab = cfg.tab.unwrap_or(PrTab::Conversation);
        let wanted = cfg
            .pr_number
            .and_then(|n| self.prs.iter().find(|p| p.number == n).cloned());
        if let Some(pr) = cfg.pr.or(wanted) {
            let pr = self.prs.iter().find(|p| p.same(&pr)).cloned().unwrap_or(pr);
            self.open_detail(pr, tab, cx);
        }
        if self.preview {
            self.ensure_preview_loaded(cx);
        }
        match cfg.modal.as_deref() {
            Some("palette") => self.run(Act::Palette, cx),
            Some("merge") => self.run(Act::Merge, cx),
            Some("comment") => self.run(Act::Write(Write::Comment), cx),
            Some("reviewers") => self.run(Act::EditReviewers, cx),
            Some("labels") => self.run(Act::EditLabels, cx),
            Some("theme") => self.run(Act::Themes, cx),
            Some("font" | "fonts") => self.run(Act::Fonts(FontTarget::Code), cx),
            Some("feedback") => self.run(Act::Feedback, cx),
            Some("extension") => self.run(Act::Extension, cx),
            Some("help") => self.run(Act::Help, cx),
            Some("confirm") => self.run(Act::Ask(Confirm::Approve), cx),
            _ => {}
        }
    }

    fn set_active(&mut self, on: bool, cx: &mut Cx) {
        self.active = on;
        crate::power::set_window_state(on, on);
        if on {
            let stale = self
                .last_refresh
                .is_none_or(|t| t.elapsed() > Duration::from_secs(30));
            if stale && !self.refreshing && !self.demo {
                self.start_refresh(cx);
            }
            self.schedule_refresh(cx);
        } else {
            self.refresh_timer = None;
        }
    }

    pub fn open_link(&mut self, link: GithubLink, cx: &mut Cx) {
        self.modal = None;
        match link {
            GithubLink::Pr { pr, tab } => {
                let pr = self.prs.iter().find(|p| p.same(&pr)).cloned().unwrap_or(pr);
                self.open_detail(pr, tab, cx);
            }
            GithubLink::PrList { repo_filter } => {
                self.detail_open = false;
                if let Some(repo) = repo_filter {
                    self.filter.filter_text = format!("#{repo}");
                    self.refilter(false, cx);
                }
            }
        }
    }

    pub fn current_pr(&self) -> Option<PR> {
        match (&self.detail, self.detail_open) {
            (Some(v), true) => Some(v.pr.clone()),
            _ => self.filtered.get(self.cursor).cloned(),
        }
    }

    /// The open PR's view, or `None` on the list.
    pub fn open(&self) -> Option<&Detail> {
        self.detail.as_ref().filter(|_| self.detail_open)
    }
    pub fn open_mut(&mut self) -> Option<&mut Detail> {
        self.detail.as_mut().filter(|_| self.detail_open)
    }

    /// With `keep` (the data changed, not the filter) the cursor stays on its PR.
    pub fn refilter(&mut self, keep: bool, cx: &mut Cx) {
        let on = self.filtered.get(self.cursor).cloned();
        let old = self.cursor;
        self.filtered = self.filter.apply(&self.prs);
        let at = on
            .filter(|_| keep)
            .and_then(|pr| self.filtered.iter().position(|p| p.same(&pr)));
        self.cursor = match at {
            Some(i) => i,
            None if keep => old.min(self.filtered.len().saturating_sub(1)),
            None => 0,
        };
        if !keep {
            cx.scroll_to("list", pt(0.0, 0.0), false);
        }
        if self.preview {
            self.ensure_preview_loaded(cx);
        }
    }

    pub fn select(&mut self, i: usize, cx: &mut Cx) {
        if self.filtered.is_empty() {
            return;
        }
        let i = i.min(self.filtered.len() - 1);
        if i != self.cursor {
            self.cursor = i;
            cx.scroll_to("preview", pt(0.0, 0.0), false);
        }
        reveal(
            cx,
            "list",
            i as f32 * crate::list::ROW_H,
            crate::list::ROW_H,
        );
        if self.preview {
            self.ensure_preview_loaded(cx);
        }
        self.schedule_hover_prefetch(cx);
    }

    /// Fingerprint of what every laid-out scroller depends on besides its own data.
    pub fn look_key(&self) -> String {
        let minute = chrono::Utc::now().timestamp() / 60;
        format!(
            "{}|{}|{}|{}|{minute}",
            current_theme().id,
            current_material().id,
            FontTarget::Ui.name(),
            FontTarget::Code.name()
        )
    }
}

/// Scrolls `key` just far enough to show the `h` points at `y`.
pub fn reveal(cx: &mut Cx, key: &str, y: f32, h: f32) {
    let s = cx.scroll(key);
    if s.viewport.h <= 0.0 {
        return;
    }
    let to = if y < s.offset.y {
        y
    } else if y + h > s.offset.y + s.viewport.h {
        y + h - s.viewport.h
    } else {
        return;
    };
    cx.scroll_to(key, pt(0.0, to), false);
}

pub fn theme() -> Theme {
    current_theme()
}

impl View for SupApp {
    fn render(&mut self, cx: &mut Cx) -> Node {
        let t = theme();
        let size = cx.window_size();
        let glass = current_material().is_glass();
        let page = if self.detail_open && self.detail.is_some() {
            crate::detail::render(self, size, cx)
        } else {
            crate::list::render(self, size, cx)
        };
        let bg = if glass {
            t.shell_wash_color()
        } else {
            t.window_bg()
        };
        stack()
            .key("root")
            .size_full()
            .bg(bg)
            .font(crate::fonts::ui())
            .color(t.text)
            .on_any_key(|this: &mut Self, e, cx| this.on_key(e, cx))
            .on_key("cmd-enter", |this: &mut Self, _, cx| this.on_cmd_enter(cx))
            .child(page)
            .child(crate::detail::gallery(self, size))
            .child(crate::modals::render(self, size))
    }
}
