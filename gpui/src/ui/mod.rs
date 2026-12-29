//! Root GPUI application state, input dispatch, async GitHub refresh, PR view, and modal routing.

mod diff_line;
pub mod diff_view;
#[cfg(test)]
mod images_app_tests;
pub mod images_on_screen;
#[cfg(test)]
mod labels_app_tests;
pub mod lazy;
pub mod list_view;
pub mod modals;
pub mod pr_view;
pub mod row_hints;
#[cfg(test)]
mod shortcuts_app_tests;
pub mod squircle;
pub mod star_fx;
mod sticky;
pub mod text_input;
pub mod threads;
#[cfg(test)]
mod threads_app_tests;

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll, Waker};
use std::time::{Duration, Instant};

struct BlockingState<T> {
    result: Option<T>,
    waker: Option<Waker>,
}

struct BlockingFuture<T> {
    state: Arc<Mutex<BlockingState<T>>>,
}

impl<T> Future for BlockingFuture<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<T> {
        let mut st = self.state.lock().unwrap();
        if let Some(res) = st.result.take() {
            Poll::Ready(res)
        } else {
            st.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

/// Runs blocking I/O or heavy CPU work on a dedicated OS thread so GPUI's background executor is never starved.
fn run_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> BlockingFuture<T> {
    let state = Arc::new(Mutex::new(BlockingState {
        result: None,
        waker: None,
    }));
    let state_bg = state.clone();
    std::thread::spawn(move || {
        let val = f();
        let waker = {
            let mut st = state_bg.lock().unwrap();
            st.result = Some(val);
            st.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    });
    BlockingFuture { state }
}

use chrono::Utc;
use gpui::{
    App, ClipboardItem, Context, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, ScrollHandle, Styled, Subscription, Window, div,
};

use crate::cache::{
    FOCUS_REFRESH_AFTER, HOVER_DELAY, MAX_WARM_PRS, PrCacheEntry, build_warm_queue,
    detail_fingerprint, load_cached_labels, load_cached_meta, load_cached_people, load_cached_prs,
    prune_disk_caches, read_pr_disk_cache, read_pr_disk_meta, read_pr_disk_patch,
    save_cached_labels, save_cached_meta, save_cached_people, save_cached_prs, str_hash,
    update_pr_disk_cache,
};
use crate::demo;
use crate::diffparse::{DiffFile, parse_unified_diff};
use crate::filter::FilterState;
use crate::github::{self, MetaCache, PR_REFRESH_BATCH, PrStub, RepoLabel, ReviewerCandidate};
use crate::highlight::highlight_files;
use crate::images::{
    ImageEntry, ImageJob, collect_detail_images, collect_diff_image_jobs, diff_file_image_urls,
    is_inline_badge_image, load_render_image, resolve_diff_refs,
};
use crate::model::{
    Label, PR, PrDetail, RequestedReviewer, ReviewRequest, StatusKind, status_kind,
};
use crate::open_in::OpenIn;
use crate::sort::{SortColumn, SortState, sort_prs};
use crate::theme::{current_theme, set_theme_by_id};
use crate::ui::diff_view::{DiffLayout, DiffRow};
use crate::ui::modals::{
    CommentModalState, ConfirmModalState, ExtensionModalState, FeedbackFocus, FeedbackModalState,
    FontModalState, FontTarget, MergeModalState, PaletteAction, PaletteState, PickerKind,
    PickerModalState, ThemeModalState, UpdateModalState, UpdatePhase, allowed_merge_methods,
    build_palette_items,
};
use crate::ui::pr_view::{
    DetailSearch, GalleryState, PrDetailViewState, PrTab, latest_review_states,
};
use crate::ui::text_input::{InputId, KeyOutcome, TextInputState};

#[derive(Clone, Debug)]
pub struct LaunchConfig {
    pub demo_mode: bool,
    pub mine_mode: bool,
    pub initial_filter: Option<String>,
    pub initial_sort: Option<SortColumn>,
    pub start_pr: Option<PR>,
    pub initial_open_pr_number: Option<i64>,
    pub initial_tab: PrTab,
    pub initial_preview: bool,
    pub initial_modal: Option<String>,
}

#[derive(Clone, Debug)]
pub enum DeviceAuthState {
    RequestingCode,
    Waiting {
        user_code: String,
        verification_uri: String,
    },
    Failed(String),
}

pub struct SupApp {
    pub focus_handle: FocusHandle,
    pub demo_mode: bool,
    pub mine_mode: bool,
    pub orgs: Vec<String>,
    pub current_user: String,

    pub prs: Vec<PR>,
    pub filtered: Vec<PR>,
    pub cursor: usize,
    pub list_state: gpui::ListState,
    /// PR list width its unmeasured rows were last given a height at.
    pub list_hinted_width: std::rc::Rc<std::cell::Cell<f32>>,
    pub hovered_row: Option<usize>,

    pub filter: FilterState,
    pub filter_mode: bool,
    pub filter_input: TextInputState,
    pub sort: SortState,

    pub loading: bool,
    pub refreshing: bool,
    pub refresh_id: u64,
    pub last_refresh: Option<Instant>,
    pub error: Option<String>,
    pub setup_copied_cmd: Option<String>,
    pub device_auth: Option<DeviceAuthState>,
    pub device_auth_session: u64,
    pub action_status: Option<String>,
    pub help_mode: bool,
    pub help_input: TextInputState,
    pub help_scroll: ScrollHandle,
    pub merging: HashMap<String, i64>,
    /// Collapse state and reply drafts of review threads.
    pub threads: HashMap<String, threads::ThreadUi>,
    /// Row the selected PR sat on before a re-sort moved it out of view; j and k go on from here.
    cursor_left_row: Option<usize>,
    /// Keys of PRs on their way to another app.
    opening_in: HashSet<String>,
    /// Labels each repository defines, by "owner/name".
    repo_labels: HashMap<String, Vec<RepoLabel>>,
    /// Repositories whose labels this run fetched or is fetching.
    labels_fetched: HashSet<String>,
    pub approving_workflows: HashSet<String>,

    // Stage b & c: PR detail view, diff view, split preview, and bounded LRU caches
    pub detail: Option<PrDetailViewState>,
    pub detail_open: bool,
    pub detail_cache: HashMap<String, Arc<PrDetail>>,
    pub detail_cache_order: VecDeque<String>,
    pub patch_cache: HashMap<String, Arc<Vec<DiffFile>>>,
    pub patch_cache_order: VecDeque<String>,
    pub patch_cache_bytes: HashMap<String, usize>,
    pub patch_cache_total_bytes: usize,
    pub binary_sizes: HashMap<String, HashMap<String, github::FileByteSizes>>,
    pub binary_sizes_pending: HashSet<String>,
    pub image_cache: HashMap<String, ImageEntry>,
    pub image_cache_order: VecDeque<String>,
    pub image_cache_bytes: usize,
    pub image_queue: VecDeque<ImageJob>,
    /// How to load each image again, and how big it was, so an evicted one keeps its box.
    pub image_jobs: HashMap<String, ImageJob>,
    pub image_sizes: HashMap<String, (u32, u32, f32)>,
    /// Images the last frame put on screen. They are never evicted.
    pub images_on_screen: images_on_screen::Shown,
    pub images_in_flight: usize,
    pub dropped_images: Vec<Arc<gpui::RenderImage>>,
    pub preview_on: bool,
    /// Width the preview was dragged to; `None` follows the window.
    pub preview_w: Option<f32>,
    pub preview_w_unsaved: bool,
    /// Pointer x plus preview width when the divider was grabbed; the sum holds while dragging.
    pub preview_grab: f32,
    pub stage_progress: f32,
    pub stage_velocity: f32,
    pub stage_last_tick: Option<Instant>,
    pub preview_scroll: ScrollHandle,
    pub preview_heights: lazy::SharedHeights,
    /// Bumped when an image arrives, since that changes card heights.
    pub image_generation: u64,

    // Stage d: modals & unsent comment drafts
    pub palette: Option<PaletteState>,
    pub merge_modal: Option<MergeModalState>,
    pub confirm_modal: Option<ConfirmModalState>,
    pub comment_modal: Option<CommentModalState>,
    pub picker_modal: Option<PickerModalState>,
    pub theme_modal: Option<ThemeModalState>,
    pub font_modal: Option<FontModalState>,
    pub feedback_modal: Option<FeedbackModalState>,
    pub extension_modal: Option<ExtensionModalState>,
    pub update_modal: Option<UpdateModalState>,
    pub available_update: Option<crate::updater::ReleaseInfo>,
    pub update_dismissed: bool,
    pub update_progress_label: Option<String>,
    pub update_active_phase: Option<UpdatePhase>,
    pub update_cancel: Option<Arc<AtomicBool>>,
    pub sup_starred: bool,
    pub sup_starring: bool,
    pub star_bursts: Vec<star_fx::StarBurst>,
    pub star_burst_seq: u64,
    pub star_combo: u32,
    pub star_last_click: Option<Instant>,
    pub drafts: HashMap<String, String>,
    /// Feedback closed before it was sent, back when the modal reopens.
    pub feedback_draft: Option<FeedbackModalState>,

    // Stage e: per-PR disk/memory cache, hover prefetch, warm-up queue, coalesced saves
    pub pr_cache: HashMap<String, PrCacheEntry>,
    pub hover_seq: u64,
    pub warm_queue: VecDeque<PR>,
    pub warm_in_flight: usize,
    pub warm_total: usize,
    pub warm_done: usize,
    pub prs_dirty: bool,
    pub prs_save_scheduled: bool,
    pub was_window_active: bool,
    pub window_visible: bool,
    pub clock_tick_gen: u64,
    pub auto_refresh_gen: u64,
    pub caret_idle_gen: u64,
    _window_subs: Vec<Subscription>,
    pub pointer_active: bool,
}

impl SupApp {
    pub fn new(cfg: LaunchConfig, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let mut orgs = Vec::new();
        let mut current_user = String::new();
        let mut prs = Vec::new();
        let mut loading = true;
        let mut refreshing = false;
        let mut last_refresh = None;

        if cfg.demo_mode {
            orgs = vec!["kestrel-labs".to_string(), "kestrel-infra".to_string()];
            current_user = "mchen-dev".to_string();
            prs = demo::demo_prs();
            loading = false;
            last_refresh = Some(Instant::now());
        } else {
            if let Ok(env_org) = std::env::var("SUP_ORG")
                && !env_org.is_empty()
            {
                orgs = env_org
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            if let Some(meta) = load_cached_meta() {
                if orgs.is_empty() && !cfg.mine_mode {
                    orgs = meta.orgs;
                }
                current_user = meta.current_user;
            }
            if let Some(cached) = load_cached_prs() {
                prs = cached;
                loading = false;
                refreshing = true;
            }
        }

        let mut sort = SortState::default();
        if let Some(col) = cfg.initial_sort {
            sort.pick(col);
        }
        sort_prs(&mut prs, sort);

        let mut filter = FilterState::new(&prs);
        if let Some(text) = cfg.initial_filter {
            filter.filter_text = text;
        }
        let initial_filter_text = filter.filter_text.clone();
        let filtered = filter.apply(&prs);

        let mut app = Self {
            focus_handle,
            demo_mode: cfg.demo_mode,
            mine_mode: cfg.mine_mode,
            orgs,
            current_user,
            prs,
            filtered,
            cursor: 0,
            list_state: gpui::ListState::new(0, gpui::ListAlignment::Top, gpui::px(240.0)),
            list_hinted_width: Default::default(),
            hovered_row: None,
            filter,
            filter_mode: false,
            filter_input: TextInputState::with_text(initial_filter_text),
            sort,
            loading,
            refreshing,
            refresh_id: 0,
            last_refresh,
            error: None,
            setup_copied_cmd: None,
            device_auth: None,
            device_auth_session: 0,
            action_status: None,
            help_mode: false,
            help_input: TextInputState::single_line(),
            help_scroll: ScrollHandle::new(),
            merging: HashMap::new(),
            threads: HashMap::new(),
            cursor_left_row: None,
            opening_in: HashSet::new(),
            repo_labels: HashMap::new(),
            labels_fetched: HashSet::new(),
            approving_workflows: HashSet::new(),
            detail: None,
            detail_open: false,
            detail_cache: HashMap::new(),
            detail_cache_order: VecDeque::new(),
            patch_cache: HashMap::new(),
            patch_cache_order: VecDeque::new(),
            patch_cache_bytes: HashMap::new(),
            patch_cache_total_bytes: 0,
            binary_sizes: HashMap::new(),
            binary_sizes_pending: HashSet::new(),
            image_cache: HashMap::new(),
            image_cache_order: VecDeque::new(),
            image_cache_bytes: 0,
            image_queue: VecDeque::new(),
            image_jobs: HashMap::new(),
            image_sizes: HashMap::new(),
            images_on_screen: Default::default(),
            images_in_flight: 0,
            dropped_images: Vec::new(),
            preview_on: cfg.initial_preview,
            preview_w: load_preview_width(),
            preview_w_unsaved: false,
            preview_grab: 0.0,
            stage_progress: if cfg.initial_preview { 1.0 } else { 0.0 },
            stage_velocity: 0.0,
            stage_last_tick: None,
            preview_scroll: ScrollHandle::new(),
            preview_heights: Default::default(),
            image_generation: 0,
            palette: None,
            merge_modal: None,
            confirm_modal: None,
            comment_modal: None,
            picker_modal: None,
            theme_modal: None,
            font_modal: None,
            feedback_modal: None,
            extension_modal: None,
            update_modal: None,
            available_update: None,
            update_dismissed: false,
            update_progress_label: None,
            update_active_phase: None,
            update_cancel: None,
            sup_starred: false,
            sup_starring: false,
            star_bursts: Vec::new(),
            star_burst_seq: 0,
            star_combo: 0,
            star_last_click: None,
            drafts: HashMap::new(),
            feedback_draft: None,
            pr_cache: HashMap::new(),
            hover_seq: 0,
            warm_queue: VecDeque::new(),
            warm_in_flight: 0,
            warm_total: 0,
            warm_done: 0,
            prs_dirty: false,
            prs_save_scheduled: false,
            was_window_active: window.is_window_active(),
            window_visible: window.is_visible(),
            clock_tick_gen: 0,
            auto_refresh_gen: 0,
            caret_idle_gen: 0,
            _window_subs: Vec::new(),
            pointer_active: false,
        };
        crate::power::set_window_state(app.was_window_active, app.window_visible);
        crate::power::note_user_input();
        app._window_subs
            .push(cx.observe_window_activation(window, |this, window, cx| {
                this.on_window_power_state_changed(window, cx);
            }));
        app._window_subs.push(
            cx.observe_window_visibility(window, |this, _vis, window, cx| {
                this.on_window_power_state_changed(window, cx);
            }),
        );

        if let Some(pr) = cfg.start_pr {
            let full = app.prs.iter().find(|p| p.same(&pr)).cloned().unwrap_or(pr);
            app.open_detail(full, cfg.initial_tab, cx);
            app.stage_progress = 2.0;
            app.stage_velocity = 0.0;
            app.stage_last_tick = None;
        } else if let Some(num) = cfg.initial_open_pr_number
            && let Some(pr) = app.prs.iter().find(|p| p.number == num).cloned()
        {
            app.open_detail(pr, cfg.initial_tab, cx);
            app.stage_progress = 2.0;
            app.stage_velocity = 0.0;
            app.stage_last_tick = None;
        }

        if app.preview_on {
            app.ensure_preview_loaded(cx);
        }

        if let Some(m) = cfg.initial_modal.as_deref() {
            match m {
                "palette" => app.open_palette(cx),
                "feedback" => app.open_feedback_modal(cx),
                "merge" => {
                    if let Some(pr) = app.current_pr() {
                        app.open_merge_modal(pr, cx);
                    }
                }
                "comment" => {
                    if let Some(pr) = app.current_pr() {
                        app.open_comment_modal("comment", pr, cx);
                    }
                }
                "picker" => {
                    if let Some(pr) = app.current_pr() {
                        app.open_picker_modal(pr, cx);
                    }
                }
                "labels" => {
                    if let Some(pr) = app.current_pr() {
                        app.open_label_picker(pr, cx);
                    }
                }
                "approve-workflows" => app.approve_workflows(cx),
                "approving-workflows" => {
                    if let Some(pr) = app.current_pr() {
                        app.approving_workflows.insert(pr.key());
                    }
                }
                "theme" => app.open_theme_modal(cx),
                "font" | "fonts" => app.open_font_modal(FontTarget::Code, cx),
                "extension" => app.open_extension_modal(cx),
                "update" => {
                    let rel = demo_update_release();
                    app.available_update = Some(rel.clone());
                    app.update_modal = Some(UpdateModalState::available(
                        crate::updater::current_app_version(),
                        rel,
                        None,
                    ));
                }
                "update-downloading" => {
                    let rel = demo_update_release();
                    app.available_update = Some(rel.clone());
                    app.update_modal =
                        Some(UpdateModalState::with_phase(UpdatePhase::Downloading {
                            release: rel,
                            downloaded: 4_120_000,
                            total: 6_341_971,
                        }));
                }
                "update-uptodate" => {
                    app.update_modal = Some(UpdateModalState::with_phase(UpdatePhase::UpToDate {
                        current: crate::updater::current_app_version(),
                    }));
                }
                _ => {}
            }
        }

        if app.demo_mode && std::env::var("SUP_DEMO_UPDATE").ok().as_deref() == Some("1") {
            app.available_update = Some(demo_update_release());
        }

        if !app.demo_mode {
            // Prune 14-day-old disk cache files in background
            cx.background_executor()
                .spawn(async move {
                    prune_disk_caches();
                })
                .detach();
            // Relative timestamp tick runs only while visible so hidden/occluded windows enter App Nap.
            app.schedule_clock_tick(cx);
            app.start_refresh(cx);
            app.schedule_hover_prefetch(cx);
            if !app.prs.is_empty() {
                app.enqueue_warm(cx);
            }
            // Quietly check whether the user has starred superultrainc/sup
            cx.spawn(async move |this, cx| {
                if let Ok(starred) = run_blocking(github::check_sup_starred).await {
                    let _ = this.update(cx, |app, cx| {
                        if app.sup_starred != starred {
                            app.sup_starred = starred;
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
            // Quiet background update check (at most once per 24h, off UI thread, silent on errors)
            if !crate::theme::is_screenshot_mode() && !crate::updater::is_update_check_disabled() {
                cx.spawn(async move |this, cx| {
                    if let Some(release) =
                        run_blocking(crate::updater::check_background_startup).await
                    {
                        let _ = this.update(cx, |app, cx| {
                            app.available_update = Some(release);
                            app.update_dismissed = false;
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
        }
        if app.active_text_input().is_some() {
            app.schedule_caret_idle_stop(cx);
        }

        app
    }

    /// Syncs macOS window activation/occlusion state with all background timers, animations,
    /// and speculative warming so unfocused/occluded Sup drops to near-zero wakeups.
    fn on_window_power_state_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        let active_now = window.is_window_active();
        let visible_now = window.is_visible();
        let was_active = self.was_window_active;
        let was_visible = self.window_visible;
        if active_now == was_active && visible_now == was_visible {
            return;
        }
        self.was_window_active = active_now;
        self.window_visible = visible_now;
        crate::power::set_window_state(active_now, visible_now);

        if !was_visible && visible_now {
            self.schedule_clock_tick(cx);
            self.pump_warm(cx);
        } else if was_visible && !visible_now {
            // Cancel periodic timers while hidden/occluded so macOS can App Nap the process.
            self.clock_tick_gen = self.clock_tick_gen.wrapping_add(1);
            self.auto_refresh_gen = self.auto_refresh_gen.wrapping_add(1);
            self.caret_idle_gen = self.caret_idle_gen.wrapping_add(1);
        }

        if !was_active && active_now {
            crate::power::note_user_input();
            if self.active_text_input().is_some() {
                self.schedule_caret_idle_stop(cx);
            }
            if !self.demo_mode && !self.refreshing {
                if self
                    .last_refresh
                    .is_some_and(|t| t.elapsed() > FOCUS_REFRESH_AFTER)
                {
                    self.start_refresh(cx);
                } else {
                    self.schedule_auto_refresh(cx);
                }
            }
        } else if was_active && !active_now {
            // Pause periodic background auto-refresh when unfocused; focus-refresh handles return.
            self.auto_refresh_gen = self.auto_refresh_gen.wrapping_add(1);
            self.caret_idle_gen = self.caret_idle_gen.wrapping_add(1);
        }
        cx.notify();
    }

    fn schedule_clock_tick(&mut self, cx: &mut Context<Self>) {
        if self.demo_mode || !self.window_visible {
            return;
        }
        self.clock_tick_gen = self.clock_tick_gen.wrapping_add(1);
        let epoch = self.clock_tick_gen;
        let interval = crate::power::clock_tick_interval(crate::power::current_power_profile());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(interval).await;
            let _ = this.update(cx, |app, cx| {
                if app.clock_tick_gen != epoch || !app.window_visible {
                    return;
                }
                cx.notify();
                app.schedule_clock_tick(cx);
            });
        })
        .detach();
    }

    fn schedule_auto_refresh(&mut self, cx: &mut Context<Self>) {
        if self.demo_mode || !self.was_window_active || !self.window_visible {
            return;
        }
        self.auto_refresh_gen = self.auto_refresh_gen.wrapping_add(1);
        let epoch = self.auto_refresh_gen;
        let interval = crate::power::auto_refresh_interval(crate::power::current_power_profile());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(interval).await;
            let _ = this.update(cx, |app, cx| {
                if app.auto_refresh_gen != epoch
                    || !app.was_window_active
                    || !app.window_visible
                    || app.refreshing
                {
                    return;
                }
                app.start_refresh(cx);
            });
        })
        .detach();
    }

    fn schedule_caret_idle_stop(&mut self, cx: &mut Context<Self>) {
        if !self.was_window_active || !self.window_visible || crate::theme::is_screenshot_mode() {
            return;
        }
        self.caret_idle_gen = self.caret_idle_gen.wrapping_add(1);
        let epoch = self.caret_idle_gen;
        let delay = Duration::from_secs(crate::power::CARET_BLINK_IDLE_SECS + 1);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |app, cx| {
                if app.caret_idle_gen == epoch && crate::power::is_caret_idle() {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn note_user_activity(&mut self, cx: &mut Context<Self>) {
        let was_idle = crate::power::is_caret_idle();
        crate::power::note_user_input();
        if self.active_text_input().is_some() {
            self.schedule_caret_idle_stop(cx);
            if was_idle {
                cx.notify();
            }
        }
    }

    pub fn row_kind(&self, pr: &PR) -> StatusKind {
        if !self.merging.is_empty() && self.merging.contains_key(&pr.key()) {
            return StatusKind::Merging;
        }
        status_kind(pr)
    }

    pub fn current_pr(&self) -> Option<PR> {
        if self.detail_open
            && let Some(v) = &self.detail
        {
            return Some(v.pr.clone());
        }
        self.filtered.get(self.cursor).cloned()
    }

    #[allow(dead_code)]
    pub fn freshness_text(&self) -> Option<String> {
        let t = self.last_refresh?;
        let elapsed = t.elapsed();
        if elapsed < Duration::from_secs(60) {
            Some("Up to date".to_string())
        } else {
            Some(format!("Updated {}m ago", elapsed.as_secs() / 60))
        }
    }

    /// With `keep_place` (the data changed, not the filter) the cursor stays on its PR and
    /// the list doesn't jump. Otherwise both go to the top.
    pub fn apply_filter(&mut self, keep_place: bool) {
        let prev = std::mem::take(&mut self.filtered);
        self.filtered = self.filter.apply(&self.prs);
        self.hovered_row = None;
        let left_row = self.cursor_left_row.take();
        let mut top = self.list_state.logical_scroll_top();
        let old_top = top.item_ix;
        // From the row heights, not the list's measurements: those are dropped for a frame
        // after a width change.
        let in_view = rows_in_view(
            top,
            prev.len(),
            self.list_state.viewport_bounds().size.height.as_f32(),
            crate::theme::current_material().is_glass(),
        );
        let cursor_in_view = (old_top..old_top + in_view).contains(&self.cursor);
        let list_len = self.filtered.len();
        if self.list_state.item_count() != list_len {
            self.list_state
                .reset_with_uniform_height(list_len, list_view::row_hint());
        }
        if !keep_place || prev.is_empty() {
            self.cursor = 0;
            self.reveal_row_with_inset(0);
            return;
        }
        let row = self.cursor.saturating_sub(old_top);
        self.cursor = kept_index(&prev, &self.filtered, self.cursor);
        // A list resting at the top stays there, so new PRs show up.
        if top.item_ix > 0 || top.offset_in_item > gpui::px(0.0) {
            top.item_ix = kept_count(&prev[..top.item_ix.min(prev.len())], &self.filtered);
        }
        self.list_state.scroll_to(top);
        // Don't pull the list to a cursor that was scrolled out of view, or to a PR that a re-sort
        // just moved away: approving one sends it to the top on the next refresh.
        if cursor_in_view {
            if (top.item_ix..top.item_ix + in_view).contains(&self.cursor) {
                self.reveal_row_with_inset(self.cursor);
            } else {
                self.cursor_left_row = Some((top.item_ix + row).min(list_len.saturating_sub(1)));
            }
        } else {
            self.cursor_left_row = left_row.map(|r| r.min(list_len.saturating_sub(1)));
        }
    }

    /// Filters again after the data changed, and loads the preview if the selected PR left the list.
    fn refilter(&mut self, cx: &mut Context<Self>) {
        let before = self.filtered.get(self.cursor).cloned();
        self.apply_filter(true);
        let moved = match (&before, self.filtered.get(self.cursor)) {
            (Some(a), Some(b)) => !a.same(b),
            (a, b) => a.is_some() != b.is_some(),
        };
        if moved && self.preview_on {
            self.preview_scroll
                .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
            self.ensure_preview_loaded(cx);
        }
    }

    /// Scrolls the PR list just enough to reveal `ix` with exact 8px top/bottom breathing room
    /// around the active selected card (matching its 8px leading/trailing horizontal padding).
    fn reveal_row_with_inset(&self, ix: usize) {
        let count = self.filtered.len();
        if count == 0 || ix >= count {
            return;
        }
        if ix == 0 {
            self.list_state.scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: gpui::px(0.0),
            });
            return;
        }
        if ix + 1 == count {
            self.list_state.scroll_to_end();
            return;
        }
        if !crate::theme::current_material().is_glass() {
            self.list_state.scroll_to_reveal_item(ix);
            return;
        }

        let vh = self.list_state.viewport_bounds().size.height.as_f32();
        if vh <= 1.0 {
            self.list_state.scroll_to_reveal_item(ix);
            return;
        }

        // Exact glass row heights inside the 2px-inset scroll viewport:
        // row 0 = 44px (6+36+2), middle = 40px (2+36+2), last = 44px (2+36+6).
        let y_of_item = |i: usize| -> f32 {
            if i == 0 {
                0.0
            } else {
                44.0 + (i - 1) as f32 * 40.0
            }
        };
        let offset_for_y = |y: f32| -> gpui::ListOffset {
            let y = y.max(0.0);
            if y < 44.0 || count <= 1 {
                gpui::ListOffset {
                    item_ix: 0,
                    offset_in_item: gpui::px(y),
                }
            } else {
                let rem = y - 44.0;
                let k = (rem / 40.0).floor() as usize;
                let item_ix = (1 + k).min(count - 1);
                let off = rem - (item_ix - 1) as f32 * 40.0;
                gpui::ListOffset {
                    item_ix,
                    offset_in_item: gpui::px(off.max(0.0)),
                }
            }
        };

        let top = self.list_state.logical_scroll_top();
        let cur_y = y_of_item(top.item_ix) + top.offset_in_item.as_f32();
        let row_top = y_of_item(ix);
        let row_bot = row_top + 40.0;
        // 2px bevel inset + 2px row py + 4px margin = exact 8px concentric inset top & bottom.
        let want_top = (row_top - 4.0).max(0.0);
        let want_bot = row_bot + 4.0;

        if want_top < cur_y {
            self.list_state.scroll_to(offset_for_y(want_top));
        } else if want_bot > cur_y + vh {
            self.list_state.scroll_to(offset_for_y(want_bot - vh));
        }
    }

    pub fn set_preview(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.preview_on == open {
            return;
        }
        self.preview_on = open;
        self.stage_last_tick = Some(Instant::now());
        if open {
            self.preview_scroll
                .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
            self.ensure_preview_loaded(cx);
        }
        cx.notify();
    }

    pub fn save_preview_width(&mut self) {
        self.preview_w_unsaved = false;
        let path = preview_width_path();
        let _ = match self.preview_w {
            Some(w) => std::fs::write(path, format!("{w:.0}")),
            None => std::fs::remove_file(path),
        };
    }

    pub fn stage_target(&self) -> f32 {
        if self.detail_open {
            2.0
        } else if self.preview_on {
            1.0
        } else {
            0.0
        }
    }

    /// Advances the unified 120Hz 3-stage spring (`0.0` = Full List, `1.0` = Split Preview,
    /// `2.0` = Full PR Detail) so List → Preview → Full PR and List → Full PR follow the exact
    /// same smooth, interruptible continuous pathway.
    pub fn step_stage_spring(&mut self, window: &Window) -> f32 {
        let target = self.stage_target();
        if crate::theme::is_screenshot_mode() || !window.is_visible() {
            self.stage_progress = target;
            self.stage_velocity = 0.0;
            self.stage_last_tick = None;
            if !self.detail_open && self.detail.is_some() {
                self.detail = None;
                self.trim_caches_after_detail_close();
            }
            return target;
        }

        if (self.stage_progress - target).abs() < 0.0015 && self.stage_velocity.abs() < 0.015 {
            self.stage_progress = target;
            self.stage_velocity = 0.0;
            self.stage_last_tick = None;
            if !self.detail_open && self.detail.is_some() {
                self.detail = None;
                self.trim_caches_after_detail_close();
            }
            return target;
        }

        let now = Instant::now();
        let dt = self
            .stage_last_tick
            .map(|prev| (now - prev).as_secs_f32().clamp(0.001, 0.032))
            .unwrap_or(1.0 / 120.0);

        let advancing = target > self.stage_progress;
        let (stiffness, damping) = if advancing {
            (320.0_f32, 32.0_f32)
        } else {
            (600.0_f32, 44.0_f32)
        };

        let sub_dt = dt * 0.25;
        for _ in 0..4 {
            let force = -stiffness * (self.stage_progress - target) - damping * self.stage_velocity;
            self.stage_velocity += force * sub_dt;
            self.stage_progress += self.stage_velocity * sub_dt;
        }

        if (self.stage_progress - target).abs() < 0.0015 && self.stage_velocity.abs() < 0.015 {
            self.stage_progress = target;
            self.stage_velocity = 0.0;
            self.stage_last_tick = None;
            if !self.detail_open && self.detail.is_some() {
                self.detail = None;
                self.trim_caches_after_detail_close();
            }
        } else {
            self.stage_last_tick = Some(now);
            window.request_animation_frame();
        }
        self.stage_progress.clamp(0.0, 2.0)
    }

    pub fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.set_preview(!self.preview_on, cx);
    }

    pub fn select_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.filtered.len() {
            self.cursor = ix;
            self.cursor_left_row = None;
            self.reveal_row_with_inset(ix);
            if self.preview_on {
                self.preview_scroll
                    .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
                self.ensure_preview_loaded(cx);
            }
            self.schedule_hover_prefetch(cx);
            cx.notify();
        }
    }

    pub fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.filtered.is_empty() {
            return;
        }
        self.pointer_active = false;
        let max_ix = (self.filtered.len() - 1) as isize;
        let from = self.cursor_left_row.unwrap_or(self.cursor);
        let next = (from as isize + delta).clamp(0, max_ix) as usize;
        self.select_row(next, cx);
    }

    pub fn pick_sort(&mut self, col: SortColumn, cx: &mut Context<Self>) {
        self.sort.pick(col);
        sort_prs(&mut self.prs, self.sort);
        self.apply_filter(false);
        self.list_state.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: gpui::px(0.0),
        });
        if self.preview_on {
            self.preview_scroll
                .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
            self.ensure_preview_loaded(cx);
        }
        cx.notify();
    }

    pub fn cycle_status_filter(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.filter.cycle_status(delta);
        self.apply_filter(false);
        cx.notify();
    }

    pub fn cycle_repo_filter(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.filter.cycle_repo(delta);
        self.apply_filter(false);
        cx.notify();
    }

    pub fn toggle_my_prs(&mut self, cx: &mut Context<Self>) {
        self.filter.toggle_my_prs(&self.current_user);
        self.apply_filter(false);
        cx.notify();
    }

    pub fn toggle_my_reviews(&mut self, cx: &mut Context<Self>) {
        self.filter.toggle_my_reviews(&self.current_user);
        self.apply_filter(false);
        cx.notify();
    }

    pub fn clear_all_filters(&mut self, cx: &mut Context<Self>) {
        self.filter_mode = false;
        self.filter_input.clear();
        self.filter.clear_all();
        self.apply_filter(false);
        cx.notify();
    }

    pub fn focus_search_input(&mut self, cx: &mut Context<Self>) {
        if self.filter_input.text != self.filter.filter_text {
            self.filter_input.set_text(self.filter.filter_text.clone());
        } else if !self.filter_mode {
            self.filter_input.move_to_end();
        }
        self.filter_mode = true;
        self.note_user_activity(cx);
        cx.notify();
    }

    fn sync_filter_from_input(&mut self) {
        self.filter.filter_text = self.filter_input.text.clone();
        self.apply_filter(false);
    }

    fn active_input_id(&self) -> Option<InputId> {
        if self.palette.is_some() {
            Some(InputId::Palette)
        } else if self.merge_modal.is_some() || self.confirm_modal.is_some() {
            None
        } else if self.comment_modal.is_some() {
            Some(InputId::Comment)
        } else if self.picker_modal.is_some() {
            Some(InputId::Picker)
        } else if let Some(m) = self.theme_modal.as_ref() {
            m.search_focused.then_some(InputId::Theme)
        } else if let Some(m) = self.font_modal.as_ref() {
            m.search_focused.then_some(InputId::Font)
        } else if let Some(fb) = self.feedback_modal.as_ref() {
            Some(match fb.focus {
                FeedbackFocus::Title => InputId::FeedbackTitle,
                FeedbackFocus::Details => InputId::FeedbackDetails,
            })
        } else if self.update_modal.is_some() || self.extension_modal.is_some() {
            None
        } else if self.help_mode {
            Some(InputId::Help)
        } else if self
            .detail
            .as_ref()
            .and_then(|v| v.search.as_ref())
            .is_some_and(|s| s.typing)
        {
            Some(InputId::TabSearch)
        } else if self.reply_thread().is_some() {
            Some(InputId::ThreadReply)
        } else if self.filter_mode {
            Some(InputId::Filter)
        } else {
            None
        }
    }

    fn input(&self, id: InputId) -> Option<&TextInputState> {
        match id {
            InputId::Palette => self.palette.as_ref().map(|m| &m.input),
            InputId::Theme => self.theme_modal.as_ref().map(|m| &m.input),
            InputId::Font => self.font_modal.as_ref().map(|m| &m.input),
            InputId::Picker => self.picker_modal.as_ref().map(|m| &m.input),
            InputId::Comment => self.comment_modal.as_ref().map(|m| &m.input),
            InputId::FeedbackTitle => self.feedback_modal.as_ref().map(|m| &m.title),
            InputId::FeedbackDetails => self.feedback_modal.as_ref().map(|m| &m.details),
            InputId::Help => Some(&self.help_input),
            InputId::TabSearch => {
                let search = self.detail.as_ref()?.search.as_ref()?;
                Some(&search.input)
            }
            InputId::Filter => Some(&self.filter_input),
            InputId::ThreadReply => {
                let (pr_key, key) = self.reply_thread()?;
                self.thread_ui(&pr_key, &key).map(|ui| &ui.input)
            }
        }
    }

    fn input_mut(&mut self, id: InputId) -> Option<&mut TextInputState> {
        match id {
            InputId::Palette => self.palette.as_mut().map(|m| &mut m.input),
            InputId::Theme => self.theme_modal.as_mut().map(|m| &mut m.input),
            InputId::Font => self.font_modal.as_mut().map(|m| &mut m.input),
            InputId::Picker => self.picker_modal.as_mut().map(|m| &mut m.input),
            InputId::Comment => self.comment_modal.as_mut().map(|m| &mut m.input),
            InputId::FeedbackTitle => self.feedback_modal.as_mut().map(|m| &mut m.title),
            InputId::FeedbackDetails => self.feedback_modal.as_mut().map(|m| &mut m.details),
            InputId::Help => Some(&mut self.help_input),
            InputId::TabSearch => {
                let search = self.detail.as_mut()?.search.as_mut()?;
                Some(&mut search.input)
            }
            InputId::Filter => Some(&mut self.filter_input),
            InputId::ThreadReply => {
                let (pr_key, key) = self.reply_thread()?;
                let key = Self::thread_ui_key(&pr_key, &key);
                // A reply on its way can't be edited.
                let ui = self.threads.get_mut(&key).filter(|ui| !ui.sending)?;
                Some(&mut ui.input)
            }
        }
    }

    fn active_text_input(&self) -> Option<&TextInputState> {
        self.input(self.active_input_id()?)
    }

    fn active_text_input_mut(&mut self) -> Option<&mut TextInputState> {
        self.input_mut(self.active_input_id()?)
    }

    pub fn input_mouse_down(
        &mut self,
        id: InputId,
        ev: &gpui::MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        self.note_user_activity(cx);
        if let Some(fb) = self.feedback_modal.as_mut() {
            match id {
                InputId::FeedbackTitle => fb.focus = FeedbackFocus::Title,
                InputId::FeedbackDetails => fb.focus = FeedbackFocus::Details,
                _ => {}
            }
        }
        if let Some(input) = self.input_mut(id) {
            input.mouse_down(ev.position, ev.click_count, ev.modifiers.shift);
        }
        if let Some(cm) = self.comment_modal.as_mut() {
            cm.refresh_mentions();
        }
        cx.notify();
    }

    pub fn input_mouse_drag(
        &mut self,
        id: InputId,
        pos: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self
            .input_mut(id)
            .is_some_and(|input| input.mouse_drag(pos))
        {
            cx.notify();
        }
    }

    fn select_all_active_input(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(input) = self.active_text_input_mut() else {
            return false;
        };
        input.select_all();
        cx.notify();
        true
    }

    fn edit_active_input(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut TextInputState) -> bool,
    ) -> bool {
        if self.active_input_id().is_none() {
            return false;
        }
        if let Some(p) = self.palette.as_mut() {
            if f(&mut p.input) {
                p.select_first();
                cx.notify();
                return true;
            }
            return false;
        }
        if let Some(tm) = self.theme_modal.as_mut()
            && tm.search_focused
        {
            let mut preview_id: Option<&'static str> = None;
            let changed = f(&mut tm.input);
            if changed {
                tm.cursor = 0;
                let list = tm.filtered();
                if let Some(first) = list.first() {
                    preview_id = Some(first.id);
                }
            }
            if let Some(id) = preview_id {
                self.apply_theme(id, false, cx);
            } else if changed {
                cx.notify();
            }
            return changed;
        }
        if let Some(fm) = self.font_modal.as_mut()
            && fm.search_focused
        {
            let target = fm.target;
            let mut preview_id: Option<String> = None;
            let changed = f(&mut fm.input);
            if changed {
                fm.cursor = 0;
                let list = fm.filtered();
                if let Some(first) = list.first() {
                    preview_id = Some(first.id.clone());
                }
            }
            if let Some(id) = preview_id {
                self.apply_font_selection(target, &id, false, cx);
            } else if changed {
                cx.notify();
            }
            return changed;
        }
        if let Some(pk) = self.picker_modal.as_mut() {
            if f(&mut pk.input) {
                pk.cursor = 0;
                cx.notify();
                return true;
            }
            return false;
        }
        if let Some(cm) = self.comment_modal.as_mut() {
            if f(&mut cm.input) {
                cm.refresh_mentions();
                cx.notify();
                return true;
            }
            return false;
        }
        if let Some(fb) = self.feedback_modal.as_mut() {
            if !fb.busy() && f(fb.active_input_mut()) {
                fb.err = None;
                cx.notify();
                return true;
            }
            return false;
        }
        if self.help_mode {
            if f(&mut self.help_input) {
                cx.notify();
                return true;
            }
            return false;
        }
        if let Some(v) = self.detail.as_mut()
            && let Some(s) = v.search.as_mut()
            && s.typing
        {
            if f(&mut s.input) {
                cx.notify();
                return true;
            }
            return false;
        }
        if self.active_input_id() == Some(InputId::ThreadReply) {
            if self.input_mut(InputId::ThreadReply).is_some_and(f) {
                self.reveal_reply();
                cx.notify();
                return true;
            }
            return false;
        }
        if self.filter_mode {
            if f(&mut self.filter_input) {
                self.sync_filter_from_input();
                cx.notify();
                return true;
            }
            return false;
        }
        false
    }

    pub fn open_selected_pr(&mut self, diff_tab: bool, cx: &mut Context<Self>) {
        if let Some(pr) = self.filtered.get(self.cursor).cloned() {
            let tab = if diff_tab {
                PrTab::Files
            } else {
                PrTab::Conversation
            };
            self.open_detail(pr, tab, cx);
        }
    }

    const MAX_DETAIL_CACHE: usize = 12;
    const MAX_PATCH_CACHE: usize = 4;
    const MAX_PATCH_CACHE_BYTES: usize = 12 * 1024 * 1024;
    const MAX_IMAGE_CACHE_BYTES: usize = 12 * 1024 * 1024;
    const IDLE_IMAGE_CACHE_BYTES: usize = 4 * 1024 * 1024;
    const IDLE_PATCH_MAX_BYTES: usize = 4 * 1024 * 1024;
    const MAX_IMAGE_CONCURRENCY: usize = 4;

    fn touch_lru(order: &mut VecDeque<String>, key: &str) {
        if let Some(pos) = order.iter().position(|k| k == key) {
            order.remove(pos);
        }
        order.push_back(key.to_string());
    }

    fn pinned_pr_keys(&self) -> (Option<String>, Option<String>) {
        let open = self.detail.as_ref().map(|v| v.pr.key());
        let cursor = self.filtered.get(self.cursor).map(|p| p.key());
        (open, cursor)
    }

    fn cache_detail(&mut self, key: String, detail: Arc<PrDetail>) {
        Self::touch_lru(&mut self.detail_cache_order, &key);
        self.detail_cache.insert(key, detail);
        if self.detail_cache.len() > Self::MAX_DETAIL_CACHE {
            let (open_k, cursor_k) = self.pinned_pr_keys();
            let mut checked = 0;
            let max_checks = self.detail_cache_order.len();
            while self.detail_cache.len() > Self::MAX_DETAIL_CACHE && checked < max_checks {
                checked += 1;
                let Some(cand) = self.detail_cache_order.pop_front() else {
                    break;
                };
                if open_k.as_deref() == Some(cand.as_str())
                    || cursor_k.as_deref() == Some(cand.as_str())
                {
                    self.detail_cache_order.push_back(cand);
                    continue;
                }
                self.detail_cache.remove(&cand);
            }
        }
    }

    fn remove_cached_patch(&mut self, key: &str) {
        self.patch_cache.remove(key);
        self.binary_sizes.remove(key);
        if let Some(prev) = self.patch_cache_bytes.remove(key) {
            self.patch_cache_total_bytes = self.patch_cache_total_bytes.saturating_sub(prev);
        }
    }

    fn cache_patch(&mut self, key: String, files: Arc<Vec<DiffFile>>) {
        let bytes = crate::diffparse::patch_estimated_bytes(&files);
        if let Some(prev) = self.patch_cache_bytes.insert(key.clone(), bytes) {
            self.patch_cache_total_bytes = self.patch_cache_total_bytes.saturating_sub(prev);
        }
        self.patch_cache_total_bytes = self.patch_cache_total_bytes.saturating_add(bytes);
        Self::touch_lru(&mut self.patch_cache_order, &key);
        self.patch_cache.insert(key, files);
        if self.patch_cache.len() > Self::MAX_PATCH_CACHE
            || self.patch_cache_total_bytes > Self::MAX_PATCH_CACHE_BYTES
        {
            let open_k = self.detail.as_ref().map(|v| v.pr.key());
            let mut checked = 0;
            let max_checks = self.patch_cache_order.len();
            while (self.patch_cache.len() > Self::MAX_PATCH_CACHE
                || (self.patch_cache_total_bytes > Self::MAX_PATCH_CACHE_BYTES
                    && self.patch_cache.len() > 1))
                && checked < max_checks
            {
                checked += 1;
                let Some(cand) = self.patch_cache_order.pop_front() else {
                    break;
                };
                if open_k.as_deref() == Some(cand.as_str()) {
                    self.patch_cache_order.push_back(cand);
                    continue;
                }
                self.remove_cached_patch(&cand);
            }
        }
    }

    fn trim_caches_after_detail_close(&mut self) {
        // Evict oversized diffs (> 4 MB) once detail is closed; they reload from SSD in < 10 ms.
        let mut kept_order = VecDeque::with_capacity(self.patch_cache_order.len());
        while let Some(k) = self.patch_cache_order.pop_front() {
            let sz = self.patch_cache_bytes.get(&k).copied().unwrap_or(0);
            if sz > Self::IDLE_PATCH_MAX_BYTES {
                self.remove_cached_patch(&k);
            } else {
                kept_order.push_back(k);
            }
        }
        self.patch_cache_order = kept_order;

        // Trim decoded images down to 4 MB when returning to the PR list, freeing both
        // Malloc Large pixel buffers and GPUI Metal atlas textures on next paint.
        // Nothing of the closed page counts as on screen any more.
        self.images_on_screen.urls.borrow_mut().clear();
        self.evict_images(Self::IDLE_IMAGE_CACHE_BYTES, None);
        // Also clear accumulated failed-image tombstones so dead URLs don't linger forever.
        self.image_cache
            .retain(|_, v| !matches!(v, ImageEntry::Failed(_)));
        crate::cache::release_unused_memory();
    }

    fn cache_image(&mut self, key: String, entry: ImageEntry) {
        if let Some(ImageEntry::Ready(old)) = self.image_cache.get(&key) {
            self.image_cache_bytes = self.image_cache_bytes.saturating_sub(old.pixel_bytes);
            self.dropped_images.push(old.render.clone());
        }
        match &entry {
            ImageEntry::Ready(loaded) => {
                self.image_cache_bytes = self.image_cache_bytes.saturating_add(loaded.pixel_bytes);
                Self::touch_lru(&mut self.image_cache_order, &key);
                let size = (loaded.width, loaded.height, loaded.scale);
                self.image_sizes.insert(key.clone(), size);
            }
            ImageEntry::Failed(_) => {
                self.image_sizes.remove(&key);
            }
            ImageEntry::Loading => {}
        }
        self.image_cache.insert(key.clone(), entry);
        self.image_generation += 1;
        self.evict_images(Self::MAX_IMAGE_CACHE_BYTES, Some(&key));
    }

    /// Drops the least recently used images over `budget`, but none that is on screen.
    fn evict_images(&mut self, budget: usize, just_added: Option<&str>) {
        let shown = self.images_on_screen.urls.borrow();
        let cache = &mut self.image_cache;
        let dropped = &mut self.dropped_images;
        images_on_screen::evict(
            &mut self.image_cache_order,
            &mut self.image_cache_bytes,
            budget,
            |key| just_added == Some(key) || shown.contains(key),
            |key| match cache.remove(key) {
                Some(ImageEntry::Ready(loaded)) => {
                    dropped.push(loaded.render);
                    loaded.pixel_bytes
                }
                _ => 0,
            },
        );
    }

    /// Loads an image that is on screen but evicted or never queued, ahead of the images
    /// nobody is looking at.
    pub fn request_image(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.image_cache.contains_key(key) {
            return;
        }
        let job = match self.image_jobs.get(key) {
            Some(job) => job.clone(),
            // A diff image at a commit or base that arrived after the images were queued.
            None if crate::github::is_github_contents_api_url(key) => ImageJob {
                key: key.to_string(),
                download_url: key.to_string(),
                alt: String::new(),
            },
            None => return,
        };
        self.image_cache
            .insert(job.key.clone(), ImageEntry::Loading);
        self.image_queue.push_front(job);
        self.pump_image_queue(cx);
    }

    pub fn open_detail(&mut self, pr: PR, tab: PrTab, cx: &mut Context<Self>) {
        let key = pr.key();
        self.fetch_labels(&pr, cx);
        let mut detail = self.detail_cache.get(&key).cloned();
        let mut files = self.patch_cache.get(&key).cloned();
        let mut loading = false;
        let mut diff_loading = false;

        if self.demo_mode {
            if let Some(entry) = demo::demo_entry_map().get(&key) {
                if detail.is_none() {
                    let d = Arc::new(entry.detail.clone());
                    detail = Some(d.clone());
                    self.cache_detail(key.clone(), d);
                }
                if files.is_none() {
                    let mut parsed = parse_unified_diff(&entry.patch);
                    highlight_files(&mut parsed);
                    let arc = Arc::new(parsed);
                    self.cache_patch(key.clone(), arc.clone());
                    files = Some(arc);
                }
            }
        } else {
            let need_disk = detail.is_none() || !self.pr_cache.contains_key(&key);
            if need_disk {
                // Synchronous fast path: load cached detail/meta from SSD ~/.cache/sup/prs/ (<2ms)
                if let Some(disk) = read_pr_disk_cache(&key) {
                    let mut loaded_d = None;
                    {
                        let entry = self.pr_cache.entry(key.clone()).or_default();
                        if let Some(d) = disk.detail {
                            entry.has_detail = true;
                            entry.detail_updated_at = d.updated_at;
                            entry.detail_fp = disk.fp;
                            entry.detail_at = disk.detail_at;
                            detail = Some(d.clone());
                            loaded_d = Some(d);
                        }
                        if disk.has_patch {
                            entry.head = disk.head;
                            entry.has_patch = true;
                        }
                    }
                    if let Some(d) = loaded_d {
                        self.cache_detail(key.clone(), d);
                    }
                }
            }
            let entry = self.pr_cache.entry(key.clone()).or_default();
            // Threads cached without ids can't be answered, so that copy counts as stale. Only
            // one not fetched by this run, or a reply without ids would be asked for forever.
            let lacks_ids = detail
                .as_ref()
                .is_some_and(|d| d.review_threads.nodes.iter().any(|t| t.id.is_empty()));
            if lacks_ids && entry.detail_fetched_instant.is_none() {
                entry.detail_at = None;
            }
            let need_detail = detail.is_none() || !entry.detail_fresh(&pr);
            let need_patch = !entry.patch_fresh(&pr);
            loading = entry.detail_pending || need_detail;
            diff_loading = entry.patch_pending || need_patch || files.is_none();
        }

        if let Some(d) = &detail {
            self.queue_images(d, false, cx);
        }

        let mut view =
            PrDetailViewState::new(pr.clone(), detail, loading, files, diff_loading, tab);
        if let Ok(lay) = std::env::var("SUP_DIFF_LAYOUT") {
            match lay.to_lowercase().as_str() {
                "split" => view.diff.layout = DiffLayout::Split,
                "unified" => view.diff.layout = DiffLayout::Unified,
                _ => {}
            }
        }
        self.detail = Some(view);
        self.detail_open = true;
        self.stage_last_tick = Some(Instant::now());
        self.action_status = None;
        cx.notify();

        if !self.demo_mode {
            self.ensure_patch_parsed(&key, cx);
            self.fetch_missing_for_pr(pr.clone(), true, cx);
            if tab == PrTab::Files {
                self.ensure_binary_sizes_loaded(&key, cx);
            }
        }
        if tab == PrTab::Files {
            self.queue_diff_images(&key, cx);
        }
    }

    pub fn ensure_binary_sizes_loaded(&mut self, pr_key: &str, cx: &mut Context<Self>) {
        if self.demo_mode
            || self.binary_sizes.contains_key(pr_key)
            || self.binary_sizes_pending.contains(pr_key)
        {
            return;
        }
        let Some(files) = self
            .detail
            .as_ref()
            .filter(|v| v.pr.key() == pr_key)
            .map(|v| v.diff.files.clone())
            .or_else(|| self.patch_cache.get(pr_key).cloned())
        else {
            return;
        };
        let specs: Vec<(String, String, String, String)> = files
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
        if specs.is_empty() {
            return;
        }
        let Some(pr) = self
            .detail
            .as_ref()
            .filter(|v| v.pr.key() == pr_key)
            .map(|v| v.pr.clone())
            .or_else(|| self.prs.iter().find(|p| p.key() == pr_key).cloned())
        else {
            return;
        };
        let detail = self
            .detail
            .as_ref()
            .filter(|v| v.pr.key() == pr_key)
            .and_then(|v| v.detail.clone())
            .or_else(|| self.detail_cache.get(pr_key).cloned());
        let (base_ref, head_ref) = resolve_diff_refs(&pr, detail.as_deref());
        if head_ref.is_empty() {
            return;
        }

        let key_owned = pr_key.to_string();
        self.binary_sizes_pending.insert(key_owned.clone());
        cx.spawn(async move |this, cx| {
            let res = run_blocking(move || {
                github::fetch_binary_file_sizes(&pr, &base_ref, &head_ref, &specs)
            })
            .await;
            let _ = this.update(cx, |app, cx| {
                app.binary_sizes_pending.remove(&key_owned);
                if let Ok(map) = res {
                    app.binary_sizes.insert(key_owned, map);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn mark_prs_dirty(&mut self, cx: &mut Context<Self>) {
        if self.demo_mode {
            return;
        }
        self.prs_dirty = true;
        if self.prs_save_scheduled {
            return;
        }
        self.prs_save_scheduled = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let _ = this.update(cx, |app, _cx| {
                app.prs_save_scheduled = false;
                if app.prs_dirty {
                    app.prs_dirty = false;
                    let snapshot = app.prs.clone();
                    std::thread::spawn(move || save_cached_prs(&snapshot));
                }
            });
        })
        .detach();
    }

    /// Prefetches the hovered PR once the cursor rests for `HOVER_DELAY` (150ms).
    /// Reads `~/.cache/sup/prs/<key>.json` off the UI thread so scrolling never stalls.
    pub fn schedule_hover_prefetch(&mut self, cx: &mut Context<Self>) {
        if self.demo_mode || self.detail_open {
            return;
        }
        let Some(pr) = self.filtered.get(self.cursor).cloned() else {
            return;
        };
        self.hover_seq += 1;
        let seq = self.hover_seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOVER_DELAY).await;
            let key = pr.key();
            let mut need_disk = false;
            let mut still_active = false;
            let _ = this.update(cx, |app, _| {
                if app.hover_seq == seq && !app.detail_open {
                    still_active = true;
                    need_disk = !app.detail_cache.contains_key(&key);
                }
            });
            if !still_active {
                return;
            }
            let disk = if need_disk {
                let k = key.clone();
                run_blocking(move || read_pr_disk_cache(&k)).await
            } else {
                None
            };
            let _ = this.update(cx, |app, cx| {
                if app.hover_seq != seq || app.detail_open {
                    return;
                }
                if !app.detail_cache.contains_key(&key)
                    && let Some(disk) = disk
                {
                    let mut loaded_detail = None;
                    if let Some(d) = disk.detail {
                        {
                            let entry = app.pr_cache.entry(key.clone()).or_default();
                            entry.has_detail = true;
                            entry.detail_updated_at = d.updated_at;
                            entry.detail_fp = disk.fp;
                            entry.detail_at = disk.detail_at;
                        }
                        app.cache_detail(key.clone(), d.clone());
                        loaded_detail = Some(d);
                    }
                    if disk.has_patch {
                        let entry = app.pr_cache.entry(key.clone()).or_default();
                        entry.head = disk.head;
                        entry.has_patch = true;
                    }
                    if app.preview_on
                        && let Some(d) = loaded_detail
                    {
                        app.queue_images(&d, false, cx);
                    }
                    cx.notify();
                }
                let want_img = app.preview_on;
                app.fetch_missing_for_pr(pr, want_img, cx);
            });
        })
        .detach();
    }

    /// Reads the cached unified diff from SSD and parses/highlights it off the UI thread.
    /// For larger diffs (> 200 lines), publishes the unhighlighted parse immediately (< 5 ms)
    /// and swaps in syntax highlighting in-place without resetting scroll position.
    pub fn ensure_patch_parsed(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.patch_cache.contains_key(key) {
            return;
        }
        let Some(entry) = self.pr_cache.get_mut(key) else {
            return;
        };
        if !entry.has_patch || entry.parsing {
            return;
        }
        entry.parsing = true;
        let expected_hash = entry.patch_hash;
        let started_dark = current_theme().is_dark;
        let key_owned = key.to_string();
        cx.spawn(async move |this, cx| {
            let key_bg = key_owned.clone();
            let stage1 = run_blocking(move || {
                let (patch, _head, hash) = read_pr_disk_patch(&key_bg)?;
                let mut files = parse_unified_diff(&patch);
                let total_lines: usize = files.iter().map(|f| f.line_count()).sum();
                let highlighted = total_lines <= 20_000;
                if highlighted {
                    highlight_files(&mut files);
                }
                Some((files, hash, highlighted))
            })
            .await;

            let mut stage2_input: Option<(Vec<DiffFile>, u64, bool)> = None;
            let _ = this.update(cx, |app, cx| {
                let Some((files, hash, highlighted)) = stage1 else {
                    let entry = app.pr_cache.entry(key_owned.clone()).or_default();
                    entry.parsing = false;
                    entry.has_patch = false;
                    return;
                };
                let now_dark = current_theme().is_dark;
                let theme_flipped = highlighted && now_dark != started_dark;
                let (still_pending, needs_reparse) = {
                    let entry = app.pr_cache.entry(key_owned.clone()).or_default();
                    if theme_flipped
                        || (expected_hash != 0 && entry.patch_hash != 0 && entry.patch_hash != hash)
                    {
                        entry.parsing = false;
                        (false, true)
                    } else {
                        entry.patch_hash = hash;
                        if highlighted {
                            entry.parsing = false;
                        }
                        (entry.patch_pending, false)
                    }
                };
                if needs_reparse {
                    app.ensure_patch_parsed(&key_owned, cx);
                    return;
                }

                let arc = if highlighted {
                    let a = Arc::new(files);
                    app.cache_patch(key_owned.clone(), a.clone());
                    a
                } else {
                    stage2_input = Some((files.clone(), hash, now_dark));
                    Arc::new(files)
                };

                let mut on_files_tab = false;
                if let Some(v) = app.detail.as_mut()
                    && v.pr.key() == key_owned
                {
                    v.diff.files = arc;
                    v.diff.loading = still_pending;
                    v.diff.rows.clear();
                    on_files_tab = v.tab == PrTab::Files;
                }
                if on_files_tab {
                    app.ensure_binary_sizes_loaded(&key_owned, cx);
                    app.queue_diff_images(&key_owned, cx);
                }
                cx.notify();
            });

            if let Some((mut files_to_hl, hash, stage2_dark)) = stage2_input {
                let highlighted = run_blocking(move || {
                    highlight_files(&mut files_to_hl);
                    Arc::new(files_to_hl)
                })
                .await;
                let _ = this.update(cx, |app, cx| {
                    let valid = {
                        let entry = app.pr_cache.entry(key_owned.clone()).or_default();
                        entry.parsing = false;
                        entry.patch_hash == hash
                    };
                    if !valid {
                        return;
                    }
                    if current_theme().is_dark != stage2_dark {
                        app.ensure_patch_parsed(&key_owned, cx);
                        return;
                    }
                    app.cache_patch(key_owned.clone(), highlighted.clone());
                    if let Some(v) = app.detail.as_mut()
                        && v.pr.key() == key_owned
                    {
                        let preserve_rows =
                            !v.diff.rows.is_empty() && v.diff.files.len() == highlighted.len();
                        v.diff.files = highlighted;
                        if !preserve_rows {
                            v.diff.rows.clear();
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub fn fetch_missing_for_pr(&mut self, pr: PR, want_images: bool, cx: &mut Context<Self>) {
        let key = pr.key();
        let entry = self.pr_cache.entry(key).or_default();
        let need_detail = !entry.detail_pending && !entry.detail_fresh(&pr);
        let need_patch = !entry.patch_pending && !entry.patch_fresh(&pr);
        if need_detail {
            entry.detail_pending = true;
        }
        if need_patch {
            entry.patch_pending = true;
        }
        if need_detail {
            self.fetch_detail_with_opts(pr.clone(), want_images, cx);
        }
        if need_patch {
            self.fetch_patch_async(pr, cx);
        }
    }

    /// Queues nearby PRs for background warm-up, throttled by power source and paused while hidden.
    pub fn enqueue_warm(&mut self, cx: &mut Context<Self>) {
        if self.demo_mode || self.prs.is_empty() || !self.window_visible {
            return;
        }
        let (concurrency, max_prs) =
            crate::power::warm_budget(crate::power::current_power_profile());
        if concurrency == 0 || max_prs == 0 {
            self.warm_queue.clear();
            self.warm_total = 0;
            self.warm_done = 0;
            return;
        }
        self.warm_queue = build_warm_queue(&self.prs, &self.filtered, self.cursor, MAX_WARM_PRS);
        self.warm_queue.truncate(max_prs);
        self.warm_total = self.warm_queue.len();
        self.warm_done = 0;
        self.pump_warm(cx);
    }

    pub fn pump_warm(&mut self, cx: &mut Context<Self>) {
        if !self.window_visible {
            return;
        }
        let (concurrency, _) = crate::power::warm_budget(crate::power::current_power_profile());
        while self.warm_in_flight < concurrency {
            let Some(pr) = self.warm_queue.pop_front() else {
                break;
            };
            let key = pr.key();
            let in_memory = self.pr_cache.contains_key(&key);
            let (mut detail_updated, mut head, mut known_fp, mut known_patch_hash) =
                (None, String::new(), 0u64, 0u64);
            if let Some(e) = self.pr_cache.get(&key) {
                if e.detail_pending || e.patch_pending {
                    self.warm_done += 1;
                    continue;
                }
                detail_updated = e.detail_updated_at;
                known_fp = e.detail_fp;
                known_patch_hash = e.patch_hash;
                if e.has_patch {
                    head = e.head.clone();
                }
                let need_d = detail_updated.is_none() || detail_updated != pr.updated_at;
                let need_p = head.is_empty() || head != pr.head_ref_oid;
                if !need_d && !need_p {
                    self.warm_done += 1;
                    continue;
                }
            }

            let entry = self.pr_cache.entry(key.clone()).or_default();
            entry.detail_pending = true;
            entry.patch_pending = true;
            self.warm_in_flight += 1;

            let pr_bg = pr.clone();
            let key_bg = key.clone();
            cx.spawn(async move |this, cx| {
                // Warm refreshes straight to the SSD disk cache and returns ONLY lightweight
                // metadata (+ optional Arc<PrDetail> if newly fetched), keeping RAM flat.
                let res = run_blocking(move || {
                    let disk_meta = if !in_memory {
                        read_pr_disk_meta(&key_bg)
                    } else {
                        None
                    };
                    if let Some(ref m) = disk_meta {
                        if m.has_detail {
                            detail_updated = m.detail_updated_at;
                            known_fp = m.detail_fp;
                        }
                        if m.has_patch {
                            head = m.head.clone();
                        }
                    }
                    let need_d = detail_updated.is_none() || detail_updated != pr_bg.updated_at;
                    let need_p = head.is_empty() || head != pr_bg.head_ref_oid;

                    let (fetched_detail, fetched_patch) = std::thread::scope(|s| {
                        let hd = need_d.then(|| s.spawn(|| github::fetch_pr_detail(&pr_bg)));
                        let hp = need_p.then(|| s.spawn(|| github::fetch_pr_patch(&pr_bg)));
                        (hd.map(|h| h.join().unwrap()), hp.map(|h| h.join().unwrap()))
                    });

                    let mut new_detail: Option<(Arc<PrDetail>, u64, chrono::DateTime<Utc>)> = None;
                    let mut raw_to_save: Option<Vec<u8>> = None;
                    let mut at_to_save = None;
                    if let Some(Ok((det, raw))) = fetched_detail {
                        let fp = detail_fingerprint(&raw);
                        let now = Utc::now();
                        if fp != known_fp {
                            raw_to_save = Some(raw);
                            at_to_save = Some(now);
                        }
                        new_detail = Some((Arc::new(det), fp, now));
                    }

                    let mut new_patch_meta: Option<(u64, String)> = None;
                    let mut patch_to_save: Option<String> = None;
                    if let Some(Ok(patch)) = fetched_patch {
                        let ph = str_hash(&patch);
                        if ph != known_patch_hash || head != pr_bg.head_ref_oid {
                            patch_to_save = Some(patch);
                        }
                        new_patch_meta = Some((ph, pr_bg.head_ref_oid.clone()));
                    }

                    if raw_to_save.is_some() || patch_to_save.is_some() {
                        let head_for_save = new_patch_meta
                            .as_ref()
                            .map(|(_, h)| h.as_str())
                            .filter(|h| !h.is_empty());
                        update_pr_disk_cache(
                            &key_bg,
                            raw_to_save.as_deref(),
                            at_to_save,
                            patch_to_save.as_deref(),
                            head_for_save,
                        );
                    }
                    // Explicitly drop raw payloads on the worker thread before crossing back to UI.
                    drop(raw_to_save);
                    drop(patch_to_save);

                    (disk_meta, new_detail, new_patch_meta)
                })
                .await;

                let (disk_meta, new_detail, new_patch_meta) = res;
                let _ = this.update(cx, |app, cx| {
                    app.warm_in_flight = app.warm_in_flight.saturating_sub(1);
                    app.warm_done += 1;
                    let is_open = app.detail.as_ref().is_some_and(|v| v.pr.key() == key);
                    let is_cursor = app.filtered.get(app.cursor).is_some_and(|p| p.key() == key);

                    let mut open_fetched_detail = None;
                    {
                        let entry = app.pr_cache.entry(key.clone()).or_default();
                        entry.detail_pending = false;
                        entry.patch_pending = false;

                        if let Some(m) = disk_meta {
                            if !entry.has_detail && m.has_detail {
                                entry.has_detail = true;
                                entry.detail_updated_at = m.detail_updated_at;
                                entry.detail_fp = m.detail_fp;
                                entry.detail_at = m.detail_at;
                            }
                            if !entry.has_patch && m.has_patch {
                                entry.has_patch = true;
                                entry.head = m.head;
                            }
                        }
                        if let Some((det, fp, now)) = new_detail {
                            entry.has_detail = true;
                            entry.detail_updated_at = det.updated_at;
                            entry.detail_fp = fp;
                            entry.detail_at = Some(now);
                            entry.detail_fetched_instant = Some(Instant::now());
                            if is_open || is_cursor {
                                open_fetched_detail = Some(det);
                            }
                        }
                        if let Some((ph, new_head)) = new_patch_meta {
                            if entry.patch_hash != ph {
                                app.patch_cache.remove(&key);
                            }
                            entry.patch_hash = ph;
                            entry.head = new_head;
                            entry.has_patch = true;
                        }
                    }
                    if let Some(det) = open_fetched_detail {
                        app.cache_detail(key.clone(), det.clone());
                        if is_open || app.preview_on {
                            app.queue_images(&det, true, cx);
                        }
                        if is_open
                            && let Some(v) = app.detail.as_mut()
                            && v.pr.key() == key
                        {
                            v.detail = Some(det);
                            v.loading = false;
                        }
                    }

                    if is_open {
                        app.ensure_patch_parsed(&key, cx);
                    }

                    app.pump_warm(cx);
                    if app.warm_queue.is_empty() && app.warm_in_flight == 0 {
                        crate::cache::release_unused_memory();
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub fn set_diff_layout(&mut self, layout: DiffLayout, cx: &mut Context<Self>) {
        if let Some(v) = self.detail.as_mut() {
            v.diff.layout = layout;
            v.diff.rows.clear();
            cx.notify();
        }
    }

    pub fn toggle_diff_wrap(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.detail.as_mut() {
            v.diff.wrap = !v.diff.wrap;
            cx.notify();
        }
    }

    pub fn toggle_diff_file_collapsed(&mut self, file_idx: usize, cx: &mut Context<Self>) {
        if let Some(v) = self.detail.as_mut()
            && let Some(f) = v.diff.files.get(file_idx)
        {
            let path = f.path().to_string();
            let now = !v.diff.is_file_collapsed(f);
            v.diff.collapsed.insert(path, now);
            let split = v.diff.last_split;
            v.diff.rebuild_rows(v.detail.as_deref(), split);
            v.diff.jump_to_file(file_idx);
            cx.notify();
        }
    }

    fn fetch_patch_async(&mut self, pr: PR, cx: &mut Context<Self>) {
        let key = pr.key();
        let head_oid = pr.head_ref_oid.clone();
        let demo_mode = self.demo_mode;
        let started_dark = current_theme().is_dark;
        let key_bg = key.clone();
        let head_bg = head_oid.clone();
        cx.spawn(async move |this, cx| {
            let res = run_blocking(move || {
                let patch = github::fetch_pr_patch(&pr)?;
                let hash = str_hash(&patch);
                if !demo_mode {
                    update_pr_disk_cache(
                        &key_bg,
                        None,
                        None,
                        Some(&patch),
                        (!head_bg.is_empty()).then_some(head_bg.as_str()),
                    );
                }
                let mut parsed = parse_unified_diff(&patch);
                let total_lines: usize = parsed.iter().map(|f| f.line_count()).sum();
                let highlighted = total_lines <= 20_000;
                if highlighted {
                    highlight_files(&mut parsed);
                }
                Ok::<(u64, Vec<DiffFile>, bool), anyhow::Error>((hash, parsed, highlighted))
            })
            .await;

            let mut stage2_input: Option<(Vec<DiffFile>, u64, bool)> = None;
            let _ = this.update(cx, |app, cx| match res {
                Ok((hash, files, highlighted)) => {
                    let now_dark = current_theme().is_dark;
                    let theme_flipped = highlighted && now_dark != started_dark;
                    let arc = if highlighted && !theme_flipped {
                        let a = Arc::new(files);
                        app.cache_patch(key.clone(), a.clone());
                        a
                    } else {
                        stage2_input = Some((files.clone(), hash, now_dark));
                        Arc::new(files)
                    };
                    let fallback_head = app
                        .detail_cache
                        .get(&key)
                        .map(|d| d.head_ref_oid.clone())
                        .unwrap_or_default();
                    let entry = app.pr_cache.entry(key.clone()).or_default();
                    entry.patch_pending = false;
                    entry.parsing = !highlighted || theme_flipped;
                    entry.patch_hash = hash;
                    entry.head = if !head_oid.is_empty() {
                        head_oid
                    } else {
                        fallback_head
                    };
                    entry.has_patch = true;
                    let mut on_files_tab = false;
                    if let Some(v) = app.detail.as_mut()
                        && v.pr.key() == key
                    {
                        v.diff.files = arc;
                        v.diff.loading = false;
                        v.diff.err = None;
                        v.diff.rows.clear();
                        on_files_tab = v.tab == PrTab::Files;
                    }
                    if on_files_tab {
                        app.ensure_binary_sizes_loaded(&key, cx);
                        app.queue_diff_images(&key, cx);
                    }
                    cx.notify();
                }
                Err(e) => {
                    if let Some(entry) = app.pr_cache.get_mut(&key) {
                        entry.patch_pending = false;
                    }
                    if let Some(v) = app.detail.as_mut()
                        && v.pr.key() == key
                    {
                        v.diff.loading = false;
                        v.diff.err = Some(e.to_string());
                    }
                    cx.notify();
                }
            });

            if let Some((mut files_to_hl, hash, stage2_dark)) = stage2_input {
                let highlighted = run_blocking(move || {
                    highlight_files(&mut files_to_hl);
                    Arc::new(files_to_hl)
                })
                .await;
                let _ = this.update(cx, |app, cx| {
                    let valid = {
                        let entry = app.pr_cache.entry(key.clone()).or_default();
                        entry.parsing = false;
                        entry.patch_hash == hash
                    };
                    if !valid {
                        return;
                    }
                    if current_theme().is_dark != stage2_dark {
                        app.ensure_patch_parsed(&key, cx);
                        return;
                    }
                    app.cache_patch(key.clone(), highlighted.clone());
                    if let Some(v) = app.detail.as_mut()
                        && v.pr.key() == key
                    {
                        let preserve_rows =
                            !v.diff.rows.is_empty() && v.diff.files.len() == highlighted.len();
                        v.diff.files = highlighted;
                        if !preserve_rows {
                            v.diff.rows.clear();
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub fn close_detail(&mut self, cx: &mut Context<Self>) {
        if !self.detail_open {
            return;
        }
        self.detail_open = false;
        self.stage_last_tick = Some(Instant::now());
        if let Some(v) = self.detail.as_mut() {
            v.merge_menu_open = false;
            v.gallery = None;
            v.search = None;
        }
        self.action_status = None;
        crate::cache::release_unused_memory();
        cx.notify();
    }

    pub fn set_detail_tab(&mut self, tab: PrTab, cx: &mut Context<Self>) {
        let pr_key = self.detail.as_ref().map(|v| v.pr.key());
        if let Some(v) = self.detail.as_mut() {
            v.tab = tab;
            v.reply_focus = None;
            cx.notify();
        }
        if tab == PrTab::Files
            && let Some(key) = pr_key
        {
            self.ensure_binary_sizes_loaded(&key, cx);
            self.queue_diff_images(&key, cx);
        }
    }

    pub fn reload_detail(&mut self, cx: &mut Context<Self>) {
        let Some(pr) = self.detail.as_ref().map(|v| v.pr.clone()) else {
            return;
        };
        if self.demo_mode {
            self.action_status = Some("Reloaded demo PR".to_string());
            cx.notify();
            return;
        }
        if let Some(v) = self.detail.as_mut() {
            v.loading = true;
            v.err = None;
            v.diff.loading = true;
            v.diff.err = None;
        }
        self.binary_sizes.remove(&pr.key());
        cx.notify();
        self.fetch_detail_async(pr.clone(), cx);
        self.fetch_patch_async(pr, cx);
    }

    fn ensure_preview_loaded(&mut self, cx: &mut Context<Self>) {
        let Some(pr) = self.filtered.get(self.cursor).cloned() else {
            return;
        };
        let key = pr.key();
        if let Some(d) = self.detail_cache.get(&key).cloned() {
            Self::touch_lru(&mut self.detail_cache_order, &key);
            self.queue_images(&d, false, cx);
            return;
        }
        if self.demo_mode {
            if let Some(entry) = demo::demo_entry_map().get(&key) {
                let d = Arc::new(entry.detail.clone());
                self.cache_detail(key, d.clone());
                self.queue_images(&d, false, cx);
                cx.notify();
            }
            return;
        }
        // Instant background disk-cache hydration for Preview (avoids waiting for 150ms hover timer
        // or network RTT when arrowing through cached PRs).
        let key_bg = key.clone();
        let pr_bg = pr.clone();
        cx.spawn(async move |this, cx| {
            let disk = run_blocking(move || read_pr_disk_cache(&key_bg)).await;
            let _ = this.update(cx, |app, cx| {
                let mut need_fetch = true;
                let mut loaded_detail = None;
                if let Some(disk) = disk {
                    if let Some(d) = disk.detail {
                        {
                            let entry = app.pr_cache.entry(key.clone()).or_default();
                            entry.has_detail = true;
                            entry.detail_updated_at = d.updated_at;
                            entry.detail_fp = disk.fp;
                            entry.detail_at = disk.detail_at;
                            if !entry.has_patch && disk.has_patch {
                                entry.head = disk.head;
                                entry.has_patch = true;
                            }
                            need_fetch = !entry.detail_fresh(&pr_bg);
                        }
                        app.cache_detail(key.clone(), d.clone());
                        loaded_detail = Some(d);
                    }
                    if app.preview_on
                        && let Some(d) = loaded_detail
                    {
                        app.queue_images(&d, false, cx);
                    }
                    cx.notify();
                }
                if need_fetch {
                    let entry = app.pr_cache.entry(key.clone()).or_default();
                    if !entry.detail_pending {
                        entry.detail_pending = true;
                        app.fetch_detail_async(pr_bg, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn fetch_detail_async(&mut self, pr: PR, cx: &mut Context<Self>) {
        self.fetch_detail_with_opts(pr, true, cx);
    }

    fn fetch_detail_with_opts(&mut self, pr: PR, want_images: bool, cx: &mut Context<Self>) {
        let key = pr.key();
        let demo_mode = self.demo_mode;
        let prev_fp = self.pr_cache.get(&key).map(|e| e.detail_fp).unwrap_or(0);
        let key_bg = key.clone();
        cx.spawn(async move |this, cx| {
            let res = run_blocking(move || {
                let (detail, raw) = github::fetch_pr_detail(&pr)?;
                let fp = detail_fingerprint(&raw);
                let now = Utc::now();
                if fp != prev_fp && !demo_mode {
                    update_pr_disk_cache(&key_bg, Some(&raw), Some(now), None, None);
                }
                Ok::<(Arc<PrDetail>, u64, chrono::DateTime<Utc>), anyhow::Error>((
                    Arc::new(detail),
                    fp,
                    now,
                ))
            })
            .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok((detail, fp, now)) => {
                    let changed = {
                        let entry = app.pr_cache.entry(key.clone()).or_default();
                        entry.detail_pending = false;
                        let changed = fp != entry.detail_fp;
                        entry.has_detail = true;
                        entry.detail_updated_at = detail.updated_at;
                        entry.detail_fp = fp;
                        entry.detail_at = Some(now);
                        entry.detail_fetched_instant = Some(Instant::now());
                        changed
                    };
                    app.cache_detail(key.clone(), detail.clone());
                    let on_files_tab = app
                        .detail
                        .as_ref()
                        .is_some_and(|v| v.pr.key() == key && v.tab == PrTab::Files);
                    if want_images {
                        app.queue_images(&detail, true, cx);
                    }
                    if let Some(v) = app.detail.as_mut()
                        && v.pr.key() == key
                    {
                        if changed || v.detail.is_none() {
                            v.detail = Some(detail);
                            v.diff.refresh_rows(v.detail.as_deref());
                        }
                        v.loading = false;
                        v.err = None;
                    }
                    // After the new detail is in place: its commits are in the image URLs.
                    if want_images && on_files_tab {
                        app.queue_diff_images(&key, cx);
                    }
                    cx.notify();
                }
                Err(e) => {
                    if let Some(entry) = app.pr_cache.get_mut(&key) {
                        entry.detail_pending = false;
                    }
                    if let Some(v) = app.detail.as_mut()
                        && v.pr.key() == key
                    {
                        v.loading = false;
                        v.err = Some(e.to_string());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn queue_images(&mut self, detail: &PrDetail, retry_failed: bool, cx: &mut Context<Self>) {
        let jobs = collect_detail_images(detail);
        self.queue_image_jobs(jobs, retry_failed, cx);
    }

    pub fn queue_diff_images(&mut self, pr_key: &str, cx: &mut Context<Self>) {
        let Some(files) = self
            .detail
            .as_ref()
            .filter(|v| v.pr.key() == pr_key)
            .map(|v| v.diff.files.clone())
            .or_else(|| self.patch_cache.get(pr_key).cloned())
        else {
            return;
        };
        if files.is_empty() {
            return;
        }
        let Some(pr) = self
            .detail
            .as_ref()
            .filter(|v| v.pr.key() == pr_key)
            .map(|v| v.pr.clone())
            .or_else(|| self.prs.iter().find(|p| p.key() == pr_key).cloned())
        else {
            return;
        };
        let detail = self
            .detail
            .as_ref()
            .filter(|v| v.pr.key() == pr_key)
            .and_then(|v| v.detail.clone())
            .or_else(|| self.detail_cache.get(pr_key).cloned());
        let (base_ref, head_ref) = resolve_diff_refs(&pr, detail.as_deref());
        let jobs = collect_diff_image_jobs(&pr, &base_ref, &head_ref, &files, self.demo_mode);
        if !jobs.is_empty() {
            self.queue_image_jobs(jobs, false, cx);
        }
    }

    pub fn queue_image_jobs(
        &mut self,
        jobs: Vec<ImageJob>,
        retry_failed: bool,
        cx: &mut Context<Self>,
    ) {
        for job in jobs {
            self.image_jobs.insert(job.key.clone(), job.clone());
            if let Some(entry) = self.image_cache.get(&job.key) {
                match entry {
                    ImageEntry::Ready(_) => {
                        Self::touch_lru(&mut self.image_cache_order, &job.key);
                        continue;
                    }
                    ImageEntry::Loading => {
                        // GitHub's signed links expire: one still waiting takes the new link.
                        if let Some(q) = self.image_queue.iter_mut().find(|q| q.key == job.key) {
                            *q = job;
                        }
                        continue;
                    }
                    ImageEntry::Failed(_) if !retry_failed => continue,
                    ImageEntry::Failed(_) => {}
                }
            }
            if job.key.starts_with("demo:") || job.download_url.starts_with("demo:") {
                let entry = match load_render_image(&job.key, &job.download_url) {
                    Ok(loaded) => ImageEntry::Ready(loaded),
                    Err(e) => ImageEntry::Failed(e.to_string()),
                };
                self.cache_image(job.key, entry);
                continue;
            }
            self.image_cache
                .insert(job.key.clone(), ImageEntry::Loading);
            self.image_queue.push_back(job);
        }
        self.pump_image_queue(cx);
    }

    fn pump_image_queue(&mut self, cx: &mut Context<Self>) {
        while self.images_in_flight < Self::MAX_IMAGE_CONCURRENCY {
            let Some(job) = self.image_queue.pop_front() else {
                break;
            };
            self.images_in_flight += 1;
            let key = job.key.clone();
            let dl = job.download_url.clone();
            cx.spawn(async move |this, cx| {
                let res = run_blocking(move || load_render_image(&key, &dl)).await;
                let _ = this.update(cx, |app, cx| {
                    app.images_in_flight = app.images_in_flight.saturating_sub(1);
                    // The link had expired, and a new one came in meanwhile.
                    if res.is_err()
                        && let Some(newer) = app.image_jobs.get(&job.key)
                        && newer.download_url != job.download_url
                    {
                        app.image_queue.push_front(newer.clone());
                        app.pump_image_queue(cx);
                        return;
                    }
                    let entry = match res {
                        Ok(loaded) => ImageEntry::Ready(loaded),
                        Err(e) => ImageEntry::Failed(e.to_string()),
                    };
                    let loaded_key = job.key.clone();
                    app.cache_image(job.key, entry);
                    // Re-measure any visible/cached diff ImagePreview row whose height just changed
                    // from loading placeholder to decoded image, without losing scroll position.
                    let demo_mode = app.demo_mode;
                    if let Some(v) = app.detail.as_mut()
                        && v.tab == PrTab::Files
                        && !v.diff.rows.is_empty()
                    {
                        let (base_ref, head_ref) = resolve_diff_refs(&v.pr, v.detail.as_deref());
                        let mut to_splice = Vec::new();
                        for (ix, row) in v.diff.rows.iter().enumerate() {
                            if let DiffRow::ImagePreview { file_idx } = row
                                && let Some(f) = v.diff.files.get(*file_idx)
                            {
                                let (b, a) =
                                    diff_file_image_urls(&v.pr, &base_ref, &head_ref, f, demo_mode);
                                if b.as_deref() == Some(loaded_key.as_str())
                                    || a.as_deref() == Some(loaded_key.as_str())
                                {
                                    to_splice.push(ix);
                                }
                            }
                        }
                        for ix in to_splice {
                            if ix < v.diff.list_state.item_count() {
                                v.diff.list_state.splice(ix..ix + 1, 1);
                            }
                        }
                    }
                    app.pump_image_queue(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub fn open_gallery_at(&mut self, target_url: &str, cx: &mut Context<Self>) {
        let Some(v) = self.detail.as_ref() else {
            return;
        };
        let mut jobs = Vec::new();
        if let Some(detail) = v.detail.as_ref() {
            jobs.extend(collect_detail_images(detail));
        }
        let (base_ref, head_ref) = resolve_diff_refs(&v.pr, v.detail.as_deref());
        jobs.extend(collect_diff_image_jobs(
            &v.pr,
            &base_ref,
            &head_ref,
            &v.diff.files,
            self.demo_mode,
        ));
        let mut seen = HashSet::new();
        let images: Vec<(String, String)> = jobs
            .into_iter()
            .filter(|j| {
                (!target_url.is_empty() && j.key == target_url)
                    || !is_inline_badge_image(&j.alt, &j.key)
            })
            .filter(|j| seen.insert(j.key.clone()))
            .map(|j| (j.key, j.alt))
            .collect();
        if images.is_empty() {
            return;
        }
        let index = images
            .iter()
            .position(|(k, _)| k == target_url)
            .unwrap_or(0);
        if let Some(v) = self.detail.as_mut() {
            v.gallery = Some(GalleryState { images, index });
            v.reply_focus = None;
            cx.notify();
        }
    }

    pub fn open_gallery(&mut self, cx: &mut Context<Self>) {
        self.open_gallery_at("", cx);
    }

    pub fn toggle_merge_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.detail.as_mut() {
            v.merge_menu_open = !v.merge_menu_open;
            v.reply_focus = None;
        }
        cx.notify();
    }

    pub fn open_in_browser(&mut self, pr: &PR) {
        crate::url_handler::open_url_in_browser(&pr.url(), true);
    }

    pub fn open_github_link(
        &mut self,
        link: crate::url_handler::GithubLink,
        cx: &mut Context<Self>,
    ) {
        // Dismiss any active overlay so the linked PR is immediately visible
        self.help_mode = false;
        self.palette = None;
        self.theme_modal = None;
        self.font_modal = None;
        self.merge_modal = None;
        self.confirm_modal = None;
        self.comment_modal = None;
        self.picker_modal = None;
        self.feedback_modal = None;
        if self.extension_modal.take().is_some() {
            self.action_status = Some("It works: GitHub PR links open in Sup".to_string());
        }

        match link {
            crate::url_handler::GithubLink::Pr { pr, tab } => {
                let resolved = self
                    .prs
                    .iter()
                    .find(|p| p.number == pr.number && p.slug().eq_ignore_ascii_case(&pr.slug()))
                    .cloned()
                    .unwrap_or(pr);
                self.open_detail(resolved, tab, cx);
                self.stage_progress = 2.0;
                self.stage_velocity = 0.0;
                cx.notify();
            }
            crate::url_handler::GithubLink::PrList { repo_filter } => {
                self.close_detail(cx);
                self.stage_progress = 0.0;
                self.stage_velocity = 0.0;
                if let Some(repo) = repo_filter {
                    let token = format!("#{repo}");
                    self.filter.filter_text = token.clone();
                    self.filter_input = TextInputState::with_text(token);
                    self.apply_filter(false);
                }
                cx.notify();
            }
        }
    }

    pub fn copy_current_pr_link(&mut self, cx: &mut Context<Self>) {
        if let Some(pr) = self.current_pr() {
            cx.write_to_clipboard(ClipboardItem::new_string(pr.url()));
            self.action_status = Some(format!("Copied PR #{} link", pr.number));
            cx.notify();
        }
    }

    pub fn copy_pr_title(&mut self, title: String, cx: &mut Context<Self>) {
        if title.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(title));
        self.action_status = Some("Copied PR title".to_string());
        cx.notify();
    }

    pub fn open_extension_modal(&mut self, cx: &mut Context<Self>) {
        self.help_mode = false;
        self.palette = None;
        self.feedback_modal = None;
        self.extension_modal = Some(ExtensionModalState::open());
        cx.notify();
    }

    /// Offers link setup once, after GitHub works, and never over something the user is doing.
    fn offer_link_setup(&mut self, cx: &mut Context<Self>) {
        static OFFERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let busy = self.detail_open
            || self.preview_on
            || self.filter_mode
            || self.help_mode
            || self.palette.is_some()
            || self.merge_modal.is_some()
            || self.confirm_modal.is_some()
            || self.comment_modal.is_some()
            || self.picker_modal.is_some()
            || self.theme_modal.is_some()
            || self.font_modal.is_some()
            || self.feedback_modal.is_some()
            || self.update_modal.is_some();
        if busy
            || crate::theme::is_screenshot_mode()
            || !crate::url_handler::link_setup_unseen()
            || OFFERED.load(std::sync::atomic::Ordering::Relaxed)
        {
            return;
        }
        let em = ExtensionModalState::open();
        OFFERED.store(true, std::sync::atomic::Ordering::Relaxed);
        // Safari can't run the extension, so there is only something to offer if Claude Code is here
        if !em.browser.is_safari || em.claude.is_some() {
            self.extension_modal = Some(em);
            cx.notify();
        }
    }

    /// Opens a real PR in the browser; with the extension on, it comes straight back to Sup.
    pub fn try_pr_link(&self) {
        let Some(em) = &self.extension_modal else {
            return;
        };
        let url = match self.prs.first() {
            Some(pr) if !self.demo_mode => pr.url(),
            _ => format!("{}/pull/55", github::SUP_REPO_URL),
        };
        crate::url_handler::open_url_in_app(&em.browser.bundle_id, &url);
    }

    pub fn copy_setup_command(&mut self, cmd: impl Into<String>, cx: &mut Context<Self>) {
        let cmd = cmd.into();
        cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
        self.setup_copied_cmd = Some(cmd.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1600))
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.setup_copied_cmd.as_deref() == Some(cmd.as_str()) {
                    app.setup_copied_cmd = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn start_github_device_login(&mut self, cx: &mut Context<Self>) {
        self.device_auth_session = self.device_auth_session.wrapping_add(1);
        let session = self.device_auth_session;
        self.device_auth = Some(DeviceAuthState::RequestingCode);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let start = match run_blocking(github::start_device_flow).await {
                Ok(s) => s,
                Err(e) => {
                    let _ = this.update(cx, |app, cx| {
                        if app.device_auth_session == session {
                            app.device_auth = Some(DeviceAuthState::Failed(e.to_string()));
                            cx.notify();
                        }
                    });
                    return;
                }
            };

            let code_for_ui = start.user_code.clone();
            let uri_for_ui = start.verification_uri.clone();
            let uri_to_open = start.verification_uri.clone();
            let code_to_copy = start.user_code.clone();
            let still_active = this
                .update(cx, |app, cx| {
                    if app.device_auth_session != session {
                        return false;
                    }
                    app.copy_setup_command(code_to_copy, cx);
                    crate::url_handler::open_url_in_browser(&uri_to_open, true);
                    app.device_auth = Some(DeviceAuthState::Waiting {
                        user_code: code_for_ui,
                        verification_uri: uri_for_ui,
                    });
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !still_active {
                return;
            }

            let deadline = Instant::now() + Duration::from_secs(start.expires_in);
            let mut interval_secs = start.interval.max(5);
            let device_code = start.device_code;

            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(interval_secs))
                    .await;

                let active = this
                    .update(cx, |app, _| app.device_auth_session == session)
                    .unwrap_or(false);
                if !active {
                    return;
                }
                if Instant::now() >= deadline {
                    let _ = this.update(cx, |app, cx| {
                        if app.device_auth_session == session {
                            app.device_auth = Some(DeviceAuthState::Failed(
                                "Code expired — click Sign in to request a new one.".to_string(),
                            ));
                            cx.notify();
                        }
                    });
                    return;
                }

                let code_clone = device_code.clone();
                let poll = run_blocking(move || github::poll_device_flow(&code_clone)).await;
                match poll {
                    github::DevicePollResult::Pending => {}
                    github::DevicePollResult::SlowDown(next_iv) => {
                        interval_secs = next_iv.max(interval_secs + 5);
                    }
                    github::DevicePollResult::Authorized(_) => {
                        let _ = this.update(cx, |app, cx| {
                            if app.device_auth_session == session {
                                app.device_auth = None;
                                app.error = None;
                                app.action_status = Some("Signed in to GitHub".to_string());
                                app.start_refresh(cx);
                                cx.notify();
                            }
                        });
                        return;
                    }
                    github::DevicePollResult::Expired => {
                        let _ = this.update(cx, |app, cx| {
                            if app.device_auth_session == session {
                                app.device_auth = Some(DeviceAuthState::Failed(
                                    "Code expired — click Sign in to request a new one."
                                        .to_string(),
                                ));
                                cx.notify();
                            }
                        });
                        return;
                    }
                    github::DevicePollResult::Denied => {
                        let _ = this.update(cx, |app, cx| {
                            if app.device_auth_session == session {
                                app.device_auth = None;
                                cx.notify();
                            }
                        });
                        return;
                    }
                    github::DevicePollResult::Error(msg) => {
                        let _ = this.update(cx, |app, cx| {
                            if app.device_auth_session == session {
                                app.device_auth = Some(DeviceAuthState::Failed(msg));
                                cx.notify();
                            }
                        });
                        return;
                    }
                }
            }
        })
        .detach();
    }

    pub fn cancel_github_device_login(&mut self, cx: &mut Context<Self>) {
        self.device_auth_session = self.device_auth_session.wrapping_add(1);
        self.device_auth = None;
        cx.notify();
    }

    pub fn sign_out_github(&mut self, cx: &mut Context<Self>) {
        self.device_auth_session = self.device_auth_session.wrapping_add(1);
        self.device_auth = None;
        github::sign_out_oauth();
        self.prs.clear();
        self.filtered.clear();
        self.detail = None;
        self.detail_open = false;
        self.preview_on = false;
        self.loading = false;
        self.refreshing = false;
        self.error = Some("not signed in to GitHub — sign in to continue".to_string());
        self.action_status = Some("Signed out of GitHub".to_string());
        cx.notify();
    }

    pub fn open_feedback_modal(&mut self, cx: &mut Context<Self>) {
        self.help_mode = false;
        self.palette = None;
        self.theme_modal = None;
        self.font_modal = None;
        if self.feedback_modal.is_none() {
            self.feedback_modal = Some(self.feedback_draft.take().unwrap_or_default());
        }
        cx.notify();
    }

    pub fn dismiss_feedback(&mut self, cx: &mut Context<Self>) {
        if let Some(mut fm) = self.feedback_modal.take()
            && fm.sent.is_none()
            && !fm.is_blank()
        {
            fm.submitting = false;
            self.feedback_draft = Some(fm);
        }
        cx.notify();
    }

    fn feedback_sent(&mut self, num: u64, status: String, cx: &mut Context<Self>) {
        self.feedback_draft = None;
        self.action_status = Some(status);
        cx.notify();
        let Some(m) = self.feedback_modal.as_mut() else {
            return;
        };
        m.submitting = false;
        m.sent = Some(num);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(900))
                .await;
            let _ = this.update(cx, |app, cx| {
                if app
                    .feedback_modal
                    .as_ref()
                    .is_some_and(|m| m.sent == Some(num))
                {
                    app.feedback_modal = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn submit_feedback(&mut self, cx: &mut Context<Self>) {
        let Some(fm) = self.feedback_modal.as_mut() else {
            return;
        };
        if fm.busy() {
            return;
        }
        let title = fm.title.text.trim().to_string();
        if title.is_empty() {
            fm.err = Some("Please enter a short summary".to_string());
            fm.focus = FeedbackFocus::Title;
            cx.notify();
            return;
        }
        let details = fm.details.text.clone();
        let cat = fm.category.label();
        fm.submitting = true;
        fm.err = None;
        let demo = self.demo_mode;
        cx.notify();

        cx.spawn(async move |this, cx| {
            if demo {
                cx.background_executor()
                    .timer(Duration::from_millis(700))
                    .await;
                let _ = this.update(cx, |app, cx| {
                    let status = "Demo mode — feedback issue simulated".to_string();
                    app.feedback_sent(0, status, cx);
                });
                return;
            }
            let res = run_blocking(move || {
                github::create_sup_feedback_issue(env!("CARGO_PKG_VERSION"), cat, &title, &details)
            })
            .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok((num, url)) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(url));
                    let status =
                        format!("Feedback submitted (#{num} in superultrainc/sup) — link copied");
                    app.feedback_sent(num, status, cx);
                }
                Err(e) => {
                    if let Some(m) = app.feedback_modal.as_mut() {
                        m.submitting = false;
                        m.err = Some(e.to_string());
                    } else {
                        app.action_status = Some(format!("Error: {e}"));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn star_sup_repo(&mut self, cx: &mut Context<Self>) {
        let origin = if self.feedback_modal.is_some() {
            star_fx::StarBurstOrigin::FeedbackModal
        } else {
            star_fx::StarBurstOrigin::Global
        };
        self.trigger_star_sup(origin, false, cx);
    }

    pub fn trigger_star_sup(
        &mut self,
        origin: star_fx::StarBurstOrigin,
        open_if_starred: bool,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        if self
            .star_last_click
            .is_some_and(|prev| now.saturating_duration_since(prev) < Duration::from_millis(2600))
        {
            self.star_combo = self.star_combo.saturating_add(1);
        } else {
            self.star_combo = 1;
        }
        self.star_last_click = Some(now);
        self.star_burst_seq = self.star_burst_seq.wrapping_add(1);

        if !crate::theme::is_screenshot_mode() {
            crate::macos_app::perform_star_haptic();
            self.star_bursts.push(star_fx::StarBurst {
                started_at: now,
                seq: self.star_burst_seq,
                combo: self.star_combo,
                origin,
            });
            while self.star_bursts.len() > star_fx::MAX_ACTIVE_BURSTS {
                self.star_bursts.remove(0);
            }
        }

        if self.sup_starred {
            if open_if_starred {
                crate::url_handler::open_url_in_browser(github::SUP_REPO_URL, true);
            }
            cx.notify();
            return;
        }

        // Optimistic instant star + fireworks so the action feels 0ms responsive!
        self.sup_starred = true;
        cx.notify();

        if self.demo_mode || self.sup_starring {
            return;
        }
        self.sup_starring = true;
        cx.spawn(async move |this, cx| {
            let res = run_blocking(github::star_sup_repo).await;
            let _ = this.update(cx, |app, cx| {
                app.sup_starring = false;
                if res.is_err() {
                    // Fine-grained tokens without star scope fall back gracefully to browser.
                    app.sup_starred = false;
                    crate::url_handler::open_url_in_browser(github::SUP_REPO_URL, true);
                    app.action_status =
                        Some("Opened superultrainc/sup to star on GitHub".to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn step_star_bursts(&mut self, window: &mut Window) {
        if crate::theme::is_screenshot_mode() || !window.is_visible() {
            self.star_bursts.clear();
            return;
        }
        if self.star_bursts.is_empty() {
            return;
        }
        let now = Instant::now();
        self.star_bursts.retain(|b| {
            now.saturating_duration_since(b.started_at).as_secs_f32() < b.origin.duration_secs()
        });
        if !self.star_bursts.is_empty() {
            window.request_animation_frame();
        }
    }

    fn handle_feedback_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let key_char = event.keystroke.key_char.as_deref();
        if key == "escape" {
            self.dismiss_feedback(cx);
            return;
        }
        if self.feedback_modal.as_ref().is_some_and(|m| m.busy()) {
            return;
        }
        if key == "tab" {
            if let Some(m) = self.feedback_modal.as_mut() {
                m.focus = match m.focus {
                    FeedbackFocus::Title => FeedbackFocus::Details,
                    FeedbackFocus::Details => FeedbackFocus::Title,
                };
                if m.focus == FeedbackFocus::Title {
                    m.title.select_all();
                }
                cx.notify();
            }
            return;
        }
        if key == "enter" && (mods.platform || mods.control) {
            self.submit_feedback(cx);
            return;
        }
        if let Some(m) = self.feedback_modal.as_mut() {
            if key == "enter" {
                match m.focus {
                    FeedbackFocus::Title => m.focus = FeedbackFocus::Details,
                    FeedbackFocus::Details => {
                        m.details.insert_str("\n");
                    }
                }
                cx.notify();
                return;
            }
            // In a one-line field ↑ and ↓ go to its ends
            let (key, mods) = match (m.focus, key) {
                (FeedbackFocus::Title, "up" | "down") => (
                    if key == "up" { "left" } else { "right" },
                    gpui::Modifiers {
                        shift: mods.shift,
                        platform: true,
                        ..Default::default()
                    },
                ),
                _ => (key, mods),
            };
            let out = m.active_input_mut().handle_key(
                key,
                key_char,
                mods,
                || cx.read_from_clipboard().and_then(|c| c.text()),
                |text| cx.write_to_clipboard(ClipboardItem::new_string(text)),
            );
            if out != KeyOutcome::NotHandled {
                m.err = None;
                cx.notify();
            }
        }
    }

    pub fn start_refresh(&mut self, cx: &mut Context<Self>) {
        if self.demo_mode {
            self.prs = demo::demo_prs();
            sort_prs(&mut self.prs, self.sort);
            self.filter.sync_repo_list(&self.prs);
            self.refilter(cx);
            self.last_refresh = Some(Instant::now());
            self.action_status = Some("Demo PR list refreshed".to_string());
            cx.notify();
            return;
        }

        self.refresh_id += 1;
        let rid = self.refresh_id;
        self.refreshing = true;
        self.error = None;
        let mine_mode = self.mine_mode;
        let initial_orgs = self.orgs.clone();
        let env_org = std::env::var("SUP_ORG").ok().filter(|s| !s.is_empty());

        cx.notify();

        cx.spawn(async move |this, cx| {
            let viewer_res = run_blocking(move || {
                github::load_gh_token()?;
                github::fetch_viewer()
            })
            .await;

            let (user, orgs) = match viewer_res {
                Ok((login, fetched_orgs)) => {
                    let resolved_orgs = if let Some(eo) = env_org {
                        eo.split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect()
                    } else if !mine_mode && !fetched_orgs.is_empty() {
                        fetched_orgs
                    } else {
                        initial_orgs
                    };
                    save_cached_meta(&MetaCache {
                        orgs: resolved_orgs.clone(),
                        current_user: login.clone(),
                    });
                    (login, resolved_orgs)
                }
                Err(e) => {
                    let _ = this.update(cx, |app, cx| {
                        if app.refresh_id == rid {
                            app.refreshing = false;
                            app.loading = false;
                            if app.prs.is_empty() {
                                app.error = Some(e.to_string());
                            } else {
                                app.action_status = Some(format!("Error: {e}"));
                            }
                            cx.notify();
                        }
                    });
                    return;
                }
            };

            let _ = this.update(cx, |app, cx| {
                if app.refresh_id == rid {
                    if !user.is_empty() {
                        app.current_user = user.clone();
                    }
                    if !orgs.is_empty() {
                        app.orgs = orgs.clone();
                    }
                    cx.notify();
                }
            });

            let shards = github::search_shards(&orgs, mine_mode);
            if shards.is_empty() {
                let _ = this.update(cx, |app, cx| {
                    if app.refresh_id == rid {
                        app.refreshing = false;
                        app.loading = false;
                        cx.notify();
                    }
                });
                return;
            }

            let discover_res = run_blocking(move || {
                let mut all_stubs: Vec<PrStub> = Vec::new();
                let mut failed = false;
                let mut first_err: Option<String> = None;
                std::thread::scope(|s| {
                    let handles: Vec<_> = shards
                        .iter()
                        .map(|q| s.spawn(move || github::discover_shard(q)))
                        .collect();
                    for h in handles {
                        match h.join().unwrap() {
                            Ok(stubs) => all_stubs.extend(stubs),
                            Err(e) => {
                                failed = true;
                                if first_err.is_none() {
                                    first_err = Some(e.to_string());
                                }
                            }
                        }
                    }
                });
                (all_stubs, failed, first_err)
            })
            .await;

            let (stubs, discover_failed, first_err) = discover_res;
            let mut need_fetch: Vec<PR> = Vec::new();

            let _ = this.update(cx, |app, cx| {
                if app.refresh_id != rid {
                    return;
                }
                if let Some(err) = first_err
                    && app.prs.is_empty()
                {
                    app.error = Some(err);
                }

                let mut index: HashMap<String, usize> = app
                    .prs
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (p.key(), i))
                    .collect();
                let mut discovered_keys: HashSet<String> = HashSet::new();

                for s in stubs {
                    let stub_pr = s.as_pr();
                    let key = stub_pr.key();
                    discovered_keys.insert(key.clone());
                    if let Some(&idx) = index.get(&key) {
                        let cur = &mut app.prs[idx];
                        if cur.partial
                            || cur.updated_at != s.updated_at
                            || cur.head_ref_oid != s.head_ref_oid
                        {
                            cur.title = s.title;
                            cur.head_ref_name = s.head_ref_name;
                            cur.is_draft = s.is_draft;
                            need_fetch.push(stub_pr);
                        }
                    } else {
                        index.insert(key, app.prs.len());
                        app.prs.push(stub_pr.clone());
                        need_fetch.push(stub_pr);
                    }
                }

                if !discover_failed {
                    app.prs.retain(|p| discovered_keys.contains(&p.key()));
                    // as the list appears: waiting for every PR's details would interrupt later
                    app.offer_link_setup(cx);
                }

                sort_prs(&mut app.prs, app.sort);
                app.filter.sync_repo_list(&app.prs);
                app.refilter(cx);
                if !app.prs.is_empty() {
                    app.loading = false;
                }
                cx.notify();
            });

            need_fetch.sort_by_key(|pr| std::cmp::Reverse(pr.number));

            for chunk in need_fetch.chunks(PR_REFRESH_BATCH) {
                let batch_vec = chunk.to_vec();
                let res = cx
                    .background_executor()
                    .spawn(async move { github::fetch_pr_batch(&batch_vec) })
                    .await;
                if let Ok(updated) = res {
                    let _ = this.update(cx, |app, cx| {
                        if app.refresh_id != rid {
                            return;
                        }
                        let mut pos_by_key: HashMap<String, usize> = app
                            .prs
                            .iter()
                            .enumerate()
                            .map(|(i, p)| (p.key(), i))
                            .collect();
                        for u in updated {
                            let uk = u.key();
                            if let Some(&pos) = pos_by_key.get(&uk) {
                                app.prs[pos] = u;
                            } else {
                                pos_by_key.insert(uk, app.prs.len());
                                app.prs.push(u);
                            }
                        }
                        sort_prs(&mut app.prs, app.sort);
                        app.filter.sync_repo_list(&app.prs);
                        app.refilter(cx);
                        app.loading = false;
                        app.mark_prs_dirty(cx);
                        cx.notify();
                    });
                }
            }

            let _ = this.update(cx, |app, cx| {
                if app.refresh_id != rid {
                    return;
                }
                app.refreshing = false;
                app.loading = false;
                if !discover_failed {
                    app.last_refresh = Some(Instant::now());
                    app.mark_prs_dirty(cx);
                    app.enqueue_warm(cx);
                }
                // Schedule next auto-refresh only while actively focused & visible (scaled by battery/LPM).
                app.schedule_auto_refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn handle_detail_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let key_char = event.keystroke.key_char.as_deref();

        // A reply field with the keyboard takes every key, so no shortcut fires while typing.
        if self.active_input_id() == Some(InputId::ThreadReply) {
            if key == "escape" {
                if let Some(v) = self.detail.as_mut() {
                    v.reply_focus = None;
                }
            } else if let Some(input) = self.input_mut(InputId::ThreadReply) {
                let handled = if key == "enter" {
                    input.insert_str("\n")
                } else {
                    input
                        .handle_key(
                            key,
                            key_char,
                            mods,
                            || cx.read_from_clipboard().and_then(|c| c.text()),
                            |text| cx.write_to_clipboard(ClipboardItem::new_string(text)),
                        )
                        .handled()
                };
                if handled {
                    self.reveal_reply();
                }
            }
            cx.notify();
            return;
        }

        // Image gallery modal intercepts keys first
        if let Some(v) = self.detail.as_mut()
            && let Some(g) = v.gallery.as_mut()
        {
            match key {
                "escape" | "q" | "i" => v.gallery = None,
                "right" | "l" | "space" => {
                    if !g.images.is_empty() {
                        g.index = (g.index + 1) % g.images.len();
                    }
                }
                "left" | "h" if !g.images.is_empty() => {
                    g.index = (g.index + g.images.len() - 1) % g.images.len();
                }
                _ => {}
            }
            cx.notify();
            return;
        }

        // In-tab `/` search input
        if let Some(v) = self.detail.as_mut()
            && let Some(s) = v.search.as_mut()
            && s.typing
        {
            match key {
                "escape" => v.search = None,
                "enter" => {
                    s.typing = false;
                    if s.input.is_empty() {
                        v.search = None;
                    }
                }
                _ => {
                    s.input.handle_key(
                        key,
                        key_char,
                        mods,
                        || cx.read_from_clipboard().and_then(|c| c.text()),
                        |text| cx.write_to_clipboard(ClipboardItem::new_string(text)),
                    );
                }
            }
            cx.notify();
            return;
        }

        if key == "escape" {
            if let Some(v) = self.detail.as_mut()
                && v.search.is_some()
            {
                v.search = None;
                cx.notify();
                return;
            }
            self.close_detail(cx);
            return;
        }

        if key == "tab" {
            if let Some(v) = self.detail.as_mut() {
                v.reply_focus = None;
                v.tab = if mods.shift {
                    v.tab.prev()
                } else {
                    v.tab.next()
                };
                cx.notify();
            }
            return;
        }

        let is_files = self.detail.as_ref().is_some_and(|v| v.tab == PrTab::Files);

        if mods.control {
            match key {
                "d" => {
                    if let Some(v) = self.detail.as_ref() {
                        if is_files {
                            v.diff.scroll_items(12);
                        } else {
                            v.scroll_by(280.0);
                        }
                    }
                    cx.notify();
                }
                "u" => {
                    if let Some(v) = self.detail.as_ref() {
                        if is_files {
                            v.diff.scroll_items(-12);
                        } else {
                            v.scroll_by(-280.0);
                        }
                    }
                    cx.notify();
                }
                "f" => {
                    if let Some(v) = self.detail.as_ref() {
                        if is_files {
                            v.diff.scroll_items(24);
                        } else {
                            v.scroll_by(520.0);
                        }
                    }
                    cx.notify();
                }
                "b" => {
                    if let Some(v) = self.detail.as_ref() {
                        if is_files {
                            v.diff.scroll_items(-24);
                        } else {
                            v.scroll_by(-520.0);
                        }
                    }
                    cx.notify();
                }
                _ => {}
            }
            return;
        }

        if mods.platform {
            return;
        }

        match key {
            "backspace" | "left" => {
                self.close_detail(cx);
                return;
            }
            "down" => {
                if let Some(v) = self.detail.as_ref() {
                    if is_files {
                        v.diff.scroll_items(3);
                    } else {
                        v.scroll_by(72.0);
                    }
                }
                cx.notify();
                return;
            }
            "up" => {
                if let Some(v) = self.detail.as_ref() {
                    if is_files {
                        v.diff.scroll_items(-3);
                    } else {
                        v.scroll_by(-72.0);
                    }
                }
                cx.notify();
                return;
            }
            "space" | "pagedown" => {
                if let Some(v) = self.detail.as_ref() {
                    if is_files {
                        v.diff.scroll_items(22);
                    } else {
                        v.scroll_by(460.0);
                    }
                }
                cx.notify();
                return;
            }
            "pageup" => {
                if let Some(v) = self.detail.as_ref() {
                    if is_files {
                        v.diff.scroll_items(-22);
                    } else {
                        v.scroll_by(-460.0);
                    }
                }
                cx.notify();
                return;
            }
            "home" => {
                if let Some(v) = self.detail.as_ref() {
                    if is_files {
                        v.diff.jump_to_file(0);
                    } else {
                        v.scroll_top();
                    }
                }
                cx.notify();
                return;
            }
            "end" => {
                if let Some(v) = self.detail.as_ref() {
                    if is_files {
                        v.diff.list_state.scroll_to_end();
                    } else {
                        v.scroll_bottom();
                    }
                }
                cx.notify();
                return;
            }
            _ => {}
        }

        match key_char {
            Some("q") => self.close_detail(cx),
            Some("j") => {
                if let Some(v) = self.detail.as_ref() {
                    if is_files {
                        v.diff.scroll_items(3);
                    } else {
                        v.scroll_by(72.0);
                    }
                }
                cx.notify();
            }
            Some("k") => {
                if let Some(v) = self.detail.as_ref() {
                    if is_files {
                        v.diff.scroll_items(-3);
                    } else {
                        v.scroll_by(-72.0);
                    }
                }
                cx.notify();
            }
            Some("g") => {
                if let Some(v) = self.detail.as_ref() {
                    if is_files {
                        v.diff.jump_to_file(0);
                    } else {
                        v.scroll_top();
                    }
                }
                cx.notify();
            }
            Some("G") => {
                if let Some(v) = self.detail.as_ref() {
                    if is_files {
                        v.diff.list_state.scroll_to_end();
                    } else {
                        v.scroll_bottom();
                    }
                }
                cx.notify();
            }
            Some("]") if is_files => {
                if let Some(v) = self.detail.as_ref() {
                    v.diff.jump_mark(&v.diff.file_marks, 1);
                }
                cx.notify();
            }
            Some("[") if is_files => {
                if let Some(v) = self.detail.as_ref() {
                    v.diff.jump_mark(&v.diff.file_marks, -1);
                }
                cx.notify();
            }
            Some("n") if is_files => {
                if let Some(v) = self.detail.as_ref() {
                    v.diff.jump_mark(&v.diff.thread_marks, 1);
                }
                cx.notify();
            }
            Some("N") if is_files => {
                if let Some(v) = self.detail.as_ref() {
                    v.diff.jump_mark(&v.diff.thread_marks, -1);
                }
                cx.notify();
            }
            Some("s") if is_files => {
                if let Some(cur) = self.detail.as_ref().map(|v| v.diff.layout) {
                    self.set_diff_layout(cur.cycle(), cx);
                }
            }
            Some("w") if is_files => self.toggle_diff_wrap(cx),
            Some("x") if is_files => {
                if let Some(fi) = self.detail.as_ref().map(|v| v.diff.current_file_index()) {
                    self.toggle_diff_file_collapsed(fi, cx);
                }
            }
            Some("1") | Some("2") | Some("3") | Some("4") => {
                if let Some(ch) = key_char.and_then(|s| s.chars().next())
                    && let Some(t) = PrTab::from_digit(ch)
                {
                    self.set_detail_tab(t, cx);
                }
            }
            Some("d") => self.set_detail_tab(PrTab::Files, cx),
            Some("i") => self.open_gallery(cx),
            Some("/") => {
                if let Some(v) = self.detail.as_mut() {
                    let existing = v
                        .search
                        .as_ref()
                        .map(|s| s.input.text.clone())
                        .unwrap_or_default();
                    v.reply_focus = None;
                    v.search = Some(DetailSearch {
                        typing: true,
                        input: TextInputState::with_text(existing),
                        match_index: 0,
                    });
                    cx.notify();
                }
            }
            Some("R") => self.reload_detail(cx),
            Some("m") => {
                if let Some(pr) = self.current_pr() {
                    self.open_merge_modal(pr, cx);
                }
            }
            Some("r") => {
                if let Some(pr) = self.current_pr() {
                    self.open_picker_modal(pr, cx);
                }
            }
            Some("l") => {
                if let Some(pr) = self.current_pr() {
                    self.open_label_picker(pr, cx);
                }
            }
            Some("A") => {
                if let Some(pr) = self.current_pr() {
                    self.open_confirm_modal("approve", pr, cx);
                }
            }
            Some("D") => {
                if let Some(pr) = self.current_pr() {
                    self.open_comment_modal("request-changes", pr, cx);
                }
            }
            Some("M") => {
                if let Some(pr) = self.current_pr() {
                    self.open_comment_modal("comment", pr, cx);
                }
            }
            Some("W") => {
                if let Some(pr) = self.current_pr() {
                    let act = if pr.is_draft { "ready" } else { "draft" };
                    self.open_confirm_modal(act, pr, cx);
                }
            }
            Some("X") => {
                if let Some(pr) = self.current_pr() {
                    self.open_confirm_modal("close", pr, cx);
                }
            }
            Some("o") => {
                if let Some(pr) = self.current_pr() {
                    self.open_in_browser(&pr);
                    self.action_status = Some(format!("Opened PR #{} in browser", pr.number));
                    cx.notify();
                }
            }
            Some("e") => {
                if let Some(pr) = self.current_pr() {
                    self.open_pr_in(pr, None, cx);
                }
            }
            Some("c") => self.copy_current_pr_link(cx),
            Some("?") => {
                self.help_mode = true;
                self.help_input.clear();
                self.help_scroll
                    .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
                cx.notify();
            }
            _ => {}
        }
    }

    pub fn open_palette(&mut self, cx: &mut Context<Self>) {
        self.help_mode = false;
        self.palette = Some(PaletteState::default());
        self.note_user_activity(cx);
        cx.notify();
    }

    pub fn open_merge_modal(&mut self, pr: PR, cx: &mut Context<Self>) {
        self.open_merge_modal_with_method(pr, None, cx);
    }

    pub fn open_merge_modal_with_method(
        &mut self,
        pr: PR,
        method_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if let Some(v) = self.detail.as_mut() {
            v.merge_menu_open = false;
        }
        let key = pr.key();
        if self.merging.contains_key(&key) {
            self.action_status = Some(format!("#{} is already merging", pr.number));
            cx.notify();
            return;
        }
        if self.demo_mode
            && !self.detail_cache.contains_key(&key)
            && let Some(entry) = demo::demo_entry_map().get(&key)
        {
            self.detail_cache
                .insert(key.clone(), Arc::new(entry.detail.clone()));
        }
        let detail = self.detail_cache.get(&key).map(|d| d.as_ref());
        let mut state = MergeModalState::new(pr.clone(), detail);
        if let Some(m) = method_id {
            state.method = m.to_string();
        }
        self.merge_modal = Some(state);
        self.action_status = None;
        cx.notify();
        if !self.demo_mode && !self.detail_cache.contains_key(&key) {
            self.fetch_detail_async(pr, cx);
        }
    }

    pub fn confirm_merge(&mut self, cx: &mut Context<Self>) {
        let Some(md) = self.merge_modal.clone() else {
            return;
        };
        let detail = self.detail_cache.get(&md.pr.key()).cloned();
        if md.block_reason(detail.as_deref()).is_some() {
            return;
        }
        let Some(method) = md.selected_method(detail.as_deref()) else {
            return;
        };
        let Some(detail) = detail else {
            return;
        };
        self.merge_modal = None;
        let pr = md.pr.clone();
        let key = pr.key();
        self.merging.insert(key.clone(), pr.number);
        self.action_status = Some(format!("Merging #{}…", pr.number));
        cx.notify();

        let delete_branch = md.delete_branch;
        let auto = md.auto;
        let admin = md.admin;
        let method_id = method.id;
        let method_label = method.label;
        let demo = self.demo_mode;
        cx.spawn(async move |this, cx| {
            if demo {
                // About as long as GitHub takes, so the demo shows the merge in progress.
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
            }
            let res = cx
                .background_executor()
                .spawn(async move {
                    if demo {
                        let done = github::MergeOutcome {
                            delete_ref: None,
                            queued: false,
                        };
                        return Ok((pr, done));
                    }
                    github::merge_pr(&pr, &detail, method_id, delete_branch, auto, admin)
                        .map(|o| (pr, o))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.merging.remove(&key);
                match res {
                    Ok((pr, outcome)) => {
                        if auto || outcome.queued {
                            for p in &mut app.prs {
                                if p.same(&pr) {
                                    if outcome.queued {
                                        p.is_in_merge_queue = true;
                                    } else {
                                        p.auto_merge_request = Some(serde_json::json!({}));
                                    }
                                }
                            }
                            app.action_status = Some(if outcome.queued {
                                format!("Added #{} to the merge queue", pr.number)
                            } else {
                                format!(
                                    "Auto-merge enabled for #{} ({})",
                                    pr.number,
                                    method_label.to_lowercase()
                                )
                            });
                        } else {
                            app.prs.retain(|p| !p.same(&pr));
                            app.filter.sync_repo_list(&app.prs);
                            app.action_status = Some(format!(
                                "Merged #{} ({})",
                                pr.number,
                                method_label.to_lowercase()
                            ));
                            app.mark_detail_merged(&key);
                            if !demo && app.detail.as_ref().is_some_and(|v| v.pr.same(&pr)) {
                                app.fetch_detail_async(pr.clone(), cx);
                            }
                            if let Some(branch) = outcome.delete_ref {
                                let pr_del = pr.clone();
                                cx.spawn(async move |this2, cx| {
                                    let del_res = cx
                                        .background_executor()
                                        .spawn(
                                            async move { github::delete_branch(&pr_del, &branch) },
                                        )
                                        .await;
                                    if let Err(e) = del_res {
                                        let _ = this2.update(cx, |a, cx| {
                                            a.action_status = Some(format!("Error: {e}"));
                                            cx.notify();
                                        });
                                    }
                                })
                                .detach();
                            }
                        }
                        app.refilter(cx);
                        if !demo {
                            save_cached_prs(&app.prs);
                        }
                    }
                    Err(e) => {
                        app.action_status = Some(format!("Error: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows an open PR as merged right away, before GitHub is asked again.
    fn mark_detail_merged(&mut self, key: &str) {
        let Some(d) = self.detail_cache.get_mut(key) else {
            return;
        };
        Arc::make_mut(d).state = "MERGED".into();
        let d = d.clone();
        if let Some(v) = self.detail.as_mut()
            && v.pr.key() == key
        {
            v.detail = Some(d);
        }
    }

    pub fn open_confirm_modal(&mut self, action: &str, pr: PR, cx: &mut Context<Self>) {
        self.confirm_modal = Some(ConfirmModalState {
            action: action.to_string(),
            pr,
        });
        cx.notify();
    }

    pub fn execute_confirm(&mut self, cx: &mut Context<Self>) {
        let Some(cm) = self.confirm_modal.take() else {
            return;
        };
        let pr = cm.pr.clone();
        let action = cm.action.clone();
        if self.demo_mode {
            match action.as_str() {
                "approve" => {
                    for p in &mut self.prs {
                        if p.same(&pr) {
                            p.review_decision = Some("APPROVED".into());
                        }
                    }
                    self.action_status = Some(format!("Approved PR #{}", pr.number));
                }
                "draft" | "ready" => {
                    let is_draft = action == "draft";
                    for p in &mut self.prs {
                        if p.same(&pr) {
                            p.is_draft = is_draft;
                        }
                    }
                    sort_prs(&mut self.prs, self.sort);
                    self.action_status = Some(if is_draft {
                        format!("Converted #{} to draft", pr.number)
                    } else {
                        format!("Marked #{} ready for review", pr.number)
                    });
                }
                "close" => {
                    self.prs.retain(|p| !p.same(&pr));
                    self.filter.sync_repo_list(&self.prs);
                    self.action_status = Some(format!("Closed #{}", pr.number));
                }
                _ => {}
            }
            self.refilter(cx);
            cx.notify();
            return;
        }

        self.action_status = Some(format!("Running {action} on #{}…", pr.number));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let pr_bg = pr.clone();
            let act_bg = action.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    match act_bg.as_str() {
                        "approve" => github::submit_review("approve", &pr_bg, ""),
                        "close" => github::close_pr(&pr_bg),
                        "draft" => github::set_draft(&pr_bg, true),
                        "ready" => github::set_draft(&pr_bg, false),
                        _ => Ok(()),
                    }
                })
                .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok(()) => {
                    match action.as_str() {
                        "approve" => {
                            for p in &mut app.prs {
                                if p.same(&pr) {
                                    p.review_decision = Some("APPROVED".into());
                                }
                            }
                            app.action_status = Some(format!("Approved PR #{}", pr.number));
                        }
                        "draft" | "ready" => {
                            let is_draft = action == "draft";
                            for p in &mut app.prs {
                                if p.same(&pr) {
                                    p.is_draft = is_draft;
                                }
                            }
                            sort_prs(&mut app.prs, app.sort);
                            app.action_status = Some(if is_draft {
                                format!("Converted #{} to draft", pr.number)
                            } else {
                                format!("Marked #{} ready for review", pr.number)
                            });
                        }
                        "close" => {
                            app.prs.retain(|p| !p.same(&pr));
                            app.filter.sync_repo_list(&app.prs);
                            app.action_status = Some(format!("Closed #{}", pr.number));
                        }
                        _ => {}
                    }
                    app.refilter(cx);
                    save_cached_prs(&app.prs);
                    if app.detail.as_ref().is_some_and(|v| v.pr.same(&pr)) {
                        app.fetch_detail_async(pr, cx);
                    }
                    cx.notify();
                }
                Err(e) => {
                    app.action_status = Some(format!("Error: {e}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Workflow runs the open PR has waiting for approval; empty while an approval is in flight.
    pub fn runs_to_approve(&self) -> Vec<i64> {
        self.detail
            .as_ref()
            .filter(|v| !self.approving_workflows.contains(&v.pr.key()))
            .and_then(|v| v.detail.as_ref())
            .map(|d| d.runs_awaiting_approval())
            .unwrap_or_default()
    }

    pub fn approve_workflows(&mut self, cx: &mut Context<Self>) {
        let ids = self.runs_to_approve();
        let Some(pr) = self.detail.as_ref().map(|v| v.pr.clone()) else {
            return;
        };
        if ids.is_empty() {
            return;
        }
        if self.demo_mode {
            self.workflows_approved(&pr, ids.len());
            cx.notify();
            return;
        }
        self.action_status = None;
        self.approving_workflows.insert(pr.key());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let pr_bg = pr.clone();
            let n = ids.len();
            let res = run_blocking(move || github::approve_workflow_runs(&pr_bg, &ids)).await;
            let _ = this.update(cx, |app, cx| {
                app.approving_workflows.remove(&pr.key());
                match res {
                    Ok(()) => app.workflows_approved(&pr, n),
                    Err(e) => app.action_status = Some(format!("Error: {e}")),
                }
                cx.notify();
            });
            // GitHub takes a moment to queue the approved runs.
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |app, cx| app.fetch_detail_with_opts(pr, false, cx));
        })
        .detach();
    }

    fn workflows_approved(&mut self, pr: &PR, n: usize) {
        let key = pr.key();
        if let Some(d) = self.detail_cache.get_mut(&key) {
            Arc::make_mut(d).queue_approved_runs();
        }
        if let Some(d) = self
            .detail
            .as_mut()
            .filter(|v| v.pr.same(pr))
            .and_then(|v| v.detail.as_mut())
        {
            Arc::make_mut(d).queue_approved_runs();
        }
        self.action_status = Some(if n == 1 {
            format!("Approved workflow on #{}", pr.number)
        } else {
            format!("Approved {n} workflows on #{}", pr.number)
        });
    }

    pub fn open_comment_modal(&mut self, action: &str, pr: PR, cx: &mut Context<Self>) {
        let draft_key = format!("{action} {}", pr.key());
        let draft = self.drafts.get(&draft_key).cloned().unwrap_or_default();
        let mut cm = CommentModalState::new(action.to_string(), pr.clone(), draft);
        let people = if self.demo_mode {
            demo_candidates()
        } else {
            load_cached_people(&pr.repository.owner.login)
        };
        let detail = self.detail_cache.get(&pr.key()).map(|d| d.as_ref());
        cm.set_people(people.clone(), detail, &self.current_user);
        self.comment_modal = Some(cm);
        self.action_status = None;
        cx.notify();

        if !self.demo_mode && people.is_empty() {
            let owner = pr.repository.owner.login.clone();
            let key = pr.key();
            cx.spawn(async move |this, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { github::fetch_reviewer_candidates(&pr) })
                    .await;
                if let Ok(cands) = res {
                    save_cached_people(&owner, &cands);
                    let _ = this.update(cx, |app, cx| {
                        let d = app.detail_cache.get(&key).cloned();
                        let user = app.current_user.clone();
                        if let Some(m) = app.comment_modal.as_mut()
                            && m.pr.key() == key
                        {
                            m.set_people(cands, d.as_deref(), &user);
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
    }

    pub fn dismiss_comment_saving_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(cm) = self.comment_modal.take() {
            let k = format!("{} {}", cm.action, cm.pr.key());
            if cm.input.is_empty() {
                self.drafts.remove(&k);
            } else {
                self.drafts.insert(k, cm.input.text);
            }
            cx.notify();
        }
    }

    pub fn submit_comment_modal(&mut self, cx: &mut Context<Self>) {
        let Some(cm) = self.comment_modal.as_ref() else {
            return;
        };
        let body = cm.input.text.trim().to_string();
        if body.is_empty() {
            return;
        }
        let cm = self.comment_modal.take().unwrap();
        let draft_key = format!("{} {}", cm.action, cm.pr.key());
        self.drafts.remove(&draft_key);
        let pr = cm.pr;
        let action = cm.action;
        let done_msg = if action == "request-changes" {
            format!("Requested changes on PR #{}", pr.number)
        } else {
            format!("Commented on PR #{}", pr.number)
        };
        if self.demo_mode {
            self.action_status = Some(done_msg);
            cx.notify();
            return;
        }
        self.action_status = Some(done_msg);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let pr_bg = pr.clone();
            let act_bg = action.clone();
            let body_bg = body.clone();
            let res = cx
                .background_executor()
                .spawn(async move { github::submit_review(&act_bg, &pr_bg, &body_bg) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Err(e) = res {
                    app.action_status = Some(format!("Error: {e}"));
                } else if app.detail.as_ref().is_some_and(|v| v.pr.same(&pr)) {
                    app.fetch_detail_async(pr, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_picker_modal(&mut self, pr: PR, cx: &mut Context<Self>) {
        let cached = if self.demo_mode {
            demo_candidates()
        } else {
            load_cached_people(&pr.repository.owner.login)
        };
        let detail = self.detail_cache.get(&pr.key()).map(|d| d.as_ref());
        let mut pk = PickerModalState::new(pr.clone(), detail, cached);
        if self.demo_mode {
            pk.stale = false;
            pk.loading = false;
        }
        self.picker_modal = Some(pk);
        cx.notify();

        if !self.demo_mode {
            let owner = pr.repository.owner.login.clone();
            let key = pr.key();
            cx.spawn(async move |this, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { github::fetch_reviewer_candidates(&pr) })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    let (latest, _) = app
                        .detail_cache
                        .get(&key)
                        .map(|d| latest_review_states(d))
                        .unwrap_or_default();
                    if let Some(pk) = app.picker_modal.as_mut()
                        && pk.kind == PickerKind::Reviewers
                        && pk.pr.key() == key
                    {
                        match res {
                            Ok(cands) => {
                                save_cached_people(&owner, &cands);
                                let author = pk.pr.author_login().to_string();
                                pk.set_candidates(cands, &author, &latest);
                            }
                            Err(e) => {
                                pk.loading = false;
                                pk.stale = false;
                                pk.err = Some(e.to_string());
                            }
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Opens on the labels already known; ones fetched while it is open are added to it.
    pub fn open_label_picker(&mut self, pr: PR, cx: &mut Context<Self>) {
        let Some(detail) = self.detail_cache.get(&pr.key()) else {
            return;
        };
        let mut pk = PickerModalState::labels(pr.clone(), detail);
        if self.demo_mode {
            pk.set_labels(demo_labels());
        } else if let Some(labels) = self.repo_labels.get(&repo_slug(&pr)) {
            pk.set_labels(labels.clone());
        }
        self.picker_modal = Some(pk);
        self.fetch_labels(&pr, cx);
        cx.notify();
    }

    /// Fetches the repository's labels unless this run already did, after loading the last copy.
    fn fetch_labels(&mut self, pr: &PR, cx: &mut Context<Self>) {
        let repo = repo_slug(pr);
        if self.demo_mode || !self.labels_fetched.insert(repo.clone()) {
            return;
        }
        if let Some(labels) = load_cached_labels(&repo) {
            self.repo_labels.insert(repo.clone(), labels);
        }
        let pr = pr.clone();
        cx.spawn(async move |this, cx| {
            let slug = repo.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    github::fetch_repo_labels(&pr)
                        .inspect(|labels| save_cached_labels(&slug, labels))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                let pk = app
                    .picker_modal
                    .as_mut()
                    .filter(|pk| pk.kind == PickerKind::Labels && repo_slug(&pk.pr) == repo);
                match res {
                    Ok(labels) => {
                        if app.repo_labels.get(&repo) != Some(&labels) {
                            if let Some(pk) = pk {
                                pk.set_labels(labels.clone());
                                cx.notify();
                            }
                            app.repo_labels.insert(repo, labels);
                        }
                    }
                    Err(e) => {
                        app.labels_fetched.remove(&repo);
                        if let Some(pk) = pk {
                            pk.loading = false;
                            pk.err = Some(e.to_string());
                            cx.notify();
                        }
                    }
                }
            });
        })
        .detach();
    }

    pub fn save_picker_modal(&mut self, cx: &mut Context<Self>) {
        let Some(mut pk) = self.picker_modal.take() else {
            return;
        };
        let (mut add, mut remove) = pk.changes();
        if add.is_empty() && remove.is_empty() {
            let vis = pk.visible();
            if let Some(c) = vis.get(pk.cursor) {
                pk.selected.insert(c.id.clone());
                (add, remove) = pk.changes();
            }
        }
        if add.is_empty() && remove.is_empty() {
            cx.notify();
            return;
        }
        let labels = pk.kind == PickerKind::Labels;
        let pr = pk.pr;
        let mut parts = Vec::new();
        if !add.is_empty() {
            let verb = if labels { "added" } else { "requested" };
            parts.push(format!("{verb} {}", add.join(", ")));
        }
        if !remove.is_empty() {
            parts.push(format!("removed {}", remove.join(", ")));
        }
        let what = if labels { "Labels" } else { "Reviewers" };
        self.action_status = Some(format!("{what}: {}", parts.join("; ")));

        // Optimistic update on detail_cache & open PR
        if let Some(d) = self.detail_cache.get_mut(&pr.key()) {
            let d_mut = Arc::make_mut(d);
            if labels {
                let on = &mut d_mut.labels.nodes;
                on.retain(|l| !remove.contains(&l.name));
                on.extend(add.iter().map(|name| Label {
                    name: name.clone(),
                    color: pk.colors.get(name).cloned().unwrap_or_default(),
                }));
            } else {
                apply_reviewer_change_to_detail(d_mut, &add, &remove);
            }
            if let Some(v) = self.detail.as_mut()
                && v.pr.same(&pr)
            {
                v.detail = Some(d.clone());
            }
        }
        cx.notify();

        if self.demo_mode {
            return;
        }

        cx.spawn(async move |this, cx| {
            let pr_bg = pr.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    if labels {
                        github::save_labels(&pr_bg, &add, &remove)
                    } else {
                        github::save_reviewers(&pr_bg, &add, &remove)
                    }
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Err(e) = res {
                    app.action_status = Some(format!("Error: {e}"));
                }
                if app.detail.as_ref().is_some_and(|v| v.pr.same(&pr)) {
                    app.fetch_detail_async(pr, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn checkout_current_pr(&mut self, cx: &mut Context<Self>) {
        let Some(pr) = self.current_pr() else {
            return;
        };
        if self.demo_mode {
            self.action_status = Some(format!(
                "Checked out #{} ({}) in ~/Development/{}",
                pr.number, pr.head_ref_name, pr.repository.name
            ));
            cx.notify();
            return;
        }
        self.action_status = Some(format!("Checking out #{}…", pr.number));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let pr_bg = pr.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    let dir = github::checkout_pr(&pr_bg)?;
                    github::write_selection_if_env(&dir);
                    Ok::<_, anyhow::Error>(dir)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(dir) => {
                        app.action_status =
                            Some(format!("Checked out #{} at {}", pr.number, dir.display()));
                    }
                    Err(e) => {
                        app.action_status = Some(format!("Error: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens `pr` in a terminal or agent app: `app`, which `e` then uses too, or the last one.
    pub fn open_pr_in(&mut self, pr: PR, app: Option<OpenIn>, cx: &mut Context<Self>) {
        let Some(to) = app.or_else(OpenIn::preferred) else {
            self.action_status =
                Some("Error: install Rex, Herdr or T3 Code, then restart Sup".to_string());
            cx.notify();
            return;
        };
        if self.demo_mode {
            self.action_status = Some(format!("Opened #{} in {}", pr.number, to.name()));
            cx.notify();
            return;
        }
        let key = pr.key();
        if !self.opening_in.insert(key.clone()) {
            return;
        }
        self.action_status = Some(format!("Opening #{} in {}…", pr.number, to.name()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { to.open(&pr).inspect(|_| to.save_preferred()) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.opening_in.remove(&key);
                app.action_status = Some(res.unwrap_or_else(|e| format!("Error: {e}")));
                cx.notify();
            });
        })
        .detach();
    }

    pub fn run_palette_action(&mut self, action: PaletteAction, cx: &mut Context<Self>) {
        match action {
            PaletteAction::OpenPr => self.open_selected_pr(false, cx),
            PaletteAction::OpenDiff => {
                if self.detail_open {
                    self.set_detail_tab(PrTab::Files, cx);
                } else {
                    self.open_selected_pr(true, cx);
                }
            }
            PaletteAction::CheckoutPr => self.checkout_current_pr(cx),
            PaletteAction::MergePr => {
                if let Some(pr) = self.current_pr() {
                    self.open_merge_modal(pr, cx);
                }
            }
            PaletteAction::ApprovePr => {
                if let Some(pr) = self.current_pr() {
                    self.open_confirm_modal("approve", pr, cx);
                }
            }
            PaletteAction::ApproveWorkflows => self.approve_workflows(cx),
            PaletteAction::RequestChanges => {
                if let Some(pr) = self.current_pr() {
                    self.open_comment_modal("request-changes", pr, cx);
                }
            }
            PaletteAction::CommentPr => {
                if let Some(pr) = self.current_pr() {
                    self.open_comment_modal("comment", pr, cx);
                }
            }
            PaletteAction::ToggleDraft => {
                if let Some(pr) = self.current_pr() {
                    let act = if pr.is_draft { "ready" } else { "draft" };
                    self.open_confirm_modal(act, pr, cx);
                }
            }
            PaletteAction::ClosePr => {
                if let Some(pr) = self.current_pr() {
                    self.open_confirm_modal("close", pr, cx);
                }
            }
            PaletteAction::EditReviewers => {
                if let Some(pr) = self.current_pr() {
                    self.open_picker_modal(pr, cx);
                }
            }
            PaletteAction::EditLabels => {
                if let Some(pr) = self.current_pr() {
                    self.open_label_picker(pr, cx);
                }
            }
            PaletteAction::OpenInBrowser => {
                if let Some(pr) = self.current_pr() {
                    self.open_in_browser(&pr);
                    self.action_status = Some(format!("Opened PR #{} in browser", pr.number));
                    cx.notify();
                }
            }
            PaletteAction::OpenIn(to) => {
                if let Some(pr) = self.current_pr() {
                    self.open_pr_in(pr, Some(to), cx);
                }
            }
            PaletteAction::OpenAllInBrowser => {
                let prs = self.filtered.clone();
                let n = prs.len();
                for pr in &prs {
                    self.open_in_browser(pr);
                }
                self.action_status = Some(format!("Opened {n} PRs in browser"));
                cx.notify();
            }
            PaletteAction::CopyLink => self.copy_current_pr_link(cx),
            PaletteAction::Refresh => {
                if self.detail_open {
                    self.reload_detail(cx);
                } else {
                    self.start_refresh(cx);
                }
            }
            PaletteAction::TogglePreview => {
                self.toggle_preview(cx);
            }
            PaletteAction::CycleStatus => self.cycle_status_filter(1, cx),
            PaletteAction::CycleRepo => self.cycle_repo_filter(1, cx),
            PaletteAction::ToggleMyPrs => self.toggle_my_prs(cx),
            PaletteAction::ToggleMyReviews => self.toggle_my_reviews(cx),
            PaletteAction::ClearFilters => self.clear_all_filters(cx),
            PaletteAction::SortBy(col) => self.pick_sort(col, cx),
            PaletteAction::JumpRepo(idx) => {
                self.filter.repo_filter_index = idx;
                self.apply_filter(false);
                cx.notify();
            }
            PaletteAction::SwitchTab(t) => self.set_detail_tab(t, cx),
            PaletteAction::CycleDiffLayout => {
                if let Some(cur) = self.detail.as_ref().map(|v| v.diff.layout) {
                    self.set_diff_layout(cur.cycle(), cx);
                }
            }
            PaletteAction::ToggleWrap => self.toggle_diff_wrap(cx),
            PaletteAction::OpenGallery => self.open_gallery(cx),
            PaletteAction::OpenThemePicker => self.open_theme_modal(cx),
            PaletteAction::OpenFontPicker(target) => self.open_font_modal(target, cx),
            PaletteAction::SelectTheme(id) => self.apply_theme(id, true, cx),
            PaletteAction::SelectMaterial(id) => {
                if let Some(mat) = crate::theme::set_material_by_id(id) {
                    crate::macos_app::apply_material_to_windows(cx);
                    self.action_status = Some(format!("Material: {}", mat.name));
                    cx.notify();
                }
            }
            PaletteAction::ToggleMatchIconTheme => {
                let next = !crate::app_icon::match_theme_enabled();
                crate::app_icon::set_match_theme(next);
                self.action_status = Some(if next {
                    format!("App icon matched to {}", current_theme().name)
                } else {
                    "App icon set to neutral Machined Titanium".to_string()
                });
                cx.notify();
            }
            PaletteAction::OpenBrowserExtension => self.open_extension_modal(cx),
            PaletteAction::RestoreDefaultBrowser => {
                match crate::url_handler::request_restore_default_browser() {
                    Ok(name) => {
                        self.action_status = Some(format!(
                            "Confirm macOS prompt to restore {name} as default browser"
                        ));
                    }
                    Err(e) => {
                        self.action_status = Some(e);
                    }
                }
                cx.notify();
            }
            PaletteAction::OpenFeedback => self.open_feedback_modal(cx),
            PaletteAction::StarSupRepo => self.star_sup_repo(cx),
            PaletteAction::CheckForUpdates => self.open_check_for_updates(cx),
            PaletteAction::SignOutGithub => self.sign_out_github(cx),
            PaletteAction::ToggleHelp => {
                self.help_mode = !self.help_mode;
                cx.notify();
            }
            PaletteAction::Quit => cx.quit(),
        }
    }

    pub fn close_update_modal(&mut self, cx: &mut Context<Self>) {
        if crate::theme::is_screenshot_mode() {
            self.update_modal = None;
            cx.notify();
            return;
        }
        let Some(um) = self.update_modal.as_mut() else {
            return;
        };
        if um.closing {
            return;
        }
        um.closing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(145))
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.update_modal.as_ref().is_some_and(|m| m.closing) {
                    app.update_modal = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn open_check_for_updates(&mut self, cx: &mut Context<Self>) {
        self.help_mode = false;
        self.palette = None;
        self.theme_modal = None;
        self.font_modal = None;
        self.feedback_modal = None;
        if let Some(active) = self.update_active_phase.clone() {
            self.update_modal = Some(UpdateModalState::with_phase(active));
            cx.notify();
            return;
        }
        let current = crate::updater::current_app_version();
        if self.demo_mode {
            let rel = demo_update_release();
            self.available_update = Some(rel.clone());
            self.update_dismissed = false;
            self.update_modal = Some(UpdateModalState::available(current, rel, None));
            cx.notify();
            return;
        }
        self.update_modal = Some(UpdateModalState::checking(current.clone()));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = run_blocking(crate::updater::check_latest_live).await;
            let _ = this.update(cx, |app, cx| {
                // Respect user cancelling the check modal before the network call finished.
                if !matches!(
                    app.update_modal.as_ref().map(|m| &m.phase),
                    Some(UpdatePhase::Checking { .. })
                ) {
                    return;
                }
                match res {
                    Ok(Some(rel)) if crate::updater::is_newer_version(&rel.version, &current) => {
                        let target_issue = crate::updater::check_current_install_target()
                            .err()
                            .map(|e| e.to_string());
                        app.available_update = Some(rel.clone());
                        app.update_dismissed = false;
                        app.update_modal =
                            Some(UpdateModalState::available(current, rel, target_issue));
                    }
                    Ok(_) => {
                        app.available_update = None;
                        app.update_modal =
                            Some(UpdateModalState::with_phase(UpdatePhase::UpToDate {
                                current,
                            }));
                    }
                    Err(e) => {
                        app.update_modal = Some(UpdateModalState::with_phase(UpdatePhase::Error {
                            message: e.to_string(),
                            release: None,
                        }));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_update_modal_for_available(&mut self, cx: &mut Context<Self>) {
        if let Some(active) = self.update_active_phase.clone() {
            self.update_modal = Some(UpdateModalState::with_phase(active));
            cx.notify();
            return;
        }
        let Some(rel) = self.available_update.clone() else {
            self.open_check_for_updates(cx);
            return;
        };
        let current = crate::updater::current_app_version();
        let target_issue = if self.demo_mode {
            None
        } else {
            crate::updater::check_current_install_target()
                .err()
                .map(|e| e.to_string())
        };
        self.help_mode = false;
        self.palette = None;
        self.update_modal = Some(UpdateModalState::available(current, rel, target_issue));
        cx.notify();
    }

    pub fn reopen_active_update_modal(&mut self, cx: &mut Context<Self>) {
        if let Some(active) = self.update_active_phase.clone() {
            self.update_modal = Some(UpdateModalState::with_phase(active));
            cx.notify();
        }
    }

    pub fn dismiss_available_update(&mut self, cx: &mut Context<Self>) {
        self.update_dismissed = true;
        if !self.demo_mode
            && let Some(rel) = self.available_update.clone()
        {
            std::thread::spawn(move || {
                crate::updater::dismiss_update_version(
                    &crate::updater::update_cache_path(),
                    &rel.version,
                );
            });
        }
        cx.notify();
    }

    pub fn cancel_update_install(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = self.update_cancel.take() {
            flag.store(true, AtomicOrdering::Relaxed);
        }
        self.update_active_phase = None;
        self.update_progress_label = None;
        self.close_update_modal(cx);
    }

    pub fn start_update_install(
        &mut self,
        release: crate::updater::ReleaseInfo,
        cx: &mut Context<Self>,
    ) {
        if let Some(active) = self.update_active_phase.clone() {
            self.update_modal = Some(UpdateModalState::with_phase(active));
            cx.notify();
            return;
        }
        let current = crate::updater::current_app_version();
        if self.demo_mode {
            self.update_modal = Some(UpdateModalState::available(
                current,
                release,
                Some("Demo mode does not modify the installed Sup.app bundle.".to_string()),
            ));
            cx.notify();
            return;
        }
        let target_app = match crate::updater::check_current_install_target() {
            Ok(path) => path,
            Err(issue) => {
                self.update_modal = Some(UpdateModalState::available(
                    current,
                    release,
                    Some(issue.to_string()),
                ));
                cx.notify();
                return;
            }
        };

        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let latest_stage: Arc<Mutex<Option<crate::updater::InstallStage>>> =
            Arc::new(Mutex::new(None));

        let init_phase = UpdatePhase::Downloading {
            release: release.clone(),
            downloaded: 0,
            total: release.zip_size,
        };
        self.update_cancel = Some(cancel.clone());
        self.update_active_phase = Some(init_phase.clone());
        self.update_progress_label = Some(format!("Updating v{}…", release.version));
        self.update_modal = Some(UpdateModalState::with_phase(init_phase));
        cx.notify();

        // Sync download/verification progress onto UI thread at ~16Hz while install runs.
        let sync_done = done.clone();
        let sync_stage = latest_stage.clone();
        let sync_rel = release.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(60))
                    .await;
                if sync_done.load(AtomicOrdering::Acquire) {
                    break;
                }
                let maybe_stage = sync_stage.lock().unwrap().take();
                let Some(stage) = maybe_stage else {
                    continue;
                };
                let (phase, lbl) = match stage {
                    crate::updater::InstallStage::FetchingChecksums => (
                        UpdatePhase::Downloading {
                            release: sync_rel.clone(),
                            downloaded: 0,
                            total: sync_rel.zip_size,
                        },
                        format!("Updating v{}…", sync_rel.version),
                    ),
                    crate::updater::InstallStage::Downloading { downloaded, total } => {
                        let pct = if total > 0 {
                            ((downloaded as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as u64
                        } else {
                            0
                        };
                        (
                            UpdatePhase::Downloading {
                                release: sync_rel.clone(),
                                downloaded,
                                total,
                            },
                            format!("Updating {pct}%"),
                        )
                    }
                    crate::updater::InstallStage::VerifyingChecksum => (
                        UpdatePhase::Verifying {
                            release: sync_rel.clone(),
                            status: "Verifying SHA-256 checksum…".to_string(),
                        },
                        "Verifying…".to_string(),
                    ),
                    crate::updater::InstallStage::Unpacking => (
                        UpdatePhase::Verifying {
                            release: sync_rel.clone(),
                            status: "Unpacking Sup.app…".to_string(),
                        },
                        "Unpacking…".to_string(),
                    ),
                    crate::updater::InstallStage::VerifyingSignature => (
                        UpdatePhase::Verifying {
                            release: sync_rel.clone(),
                            status: "Verifying Apple Developer ID signature…".to_string(),
                        },
                        "Verifying…".to_string(),
                    ),
                    crate::updater::InstallStage::Installing => (
                        UpdatePhase::Installing {
                            release: sync_rel.clone(),
                        },
                        "Installing…".to_string(),
                    ),
                };
                let ok = this.update(cx, |app, cx| {
                    app.update_active_phase = Some(phase.clone());
                    app.update_progress_label = Some(lbl);
                    if let Some(um) = app.update_modal.as_mut()
                        && !um.closing
                    {
                        um.phase = phase;
                    }
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();

        let rel_bg = release.clone();
        let target_bg = target_app.clone();
        let cancel_bg = cancel.clone();
        let stage_bg = latest_stage;
        let done_bg = done;
        cx.spawn(async move |this, cx| {
            let res = run_blocking(move || {
                let out = crate::updater::download_and_install_to_bundle(
                    &rel_bg,
                    &target_bg,
                    &cancel_bg,
                    |st| {
                        *stage_bg.lock().unwrap() = Some(st);
                    },
                );
                done_bg.store(true, AtomicOrdering::Release);
                out
            })
            .await;

            let _ = this.update(cx, |app, cx| {
                app.update_active_phase = None;
                app.update_progress_label = None;
                app.update_cancel = None;
                match res {
                    Ok(()) => {
                        if let Err(e) =
                            crate::updater::spawn_relaunch_helper(&target_app, std::process::id())
                        {
                            app.update_modal = Some(UpdateModalState::with_phase(
                                UpdatePhase::Error {
                                    message: format!(
                                        "Updated Sup.app successfully, but relaunch failed: {e}. Please reopen Sup."
                                    ),
                                    release: Some(release),
                                },
                            ));
                            cx.notify();
                        } else {
                            cx.quit();
                        }
                    }
                    Err(e) => {
                        if cancel.load(AtomicOrdering::Relaxed) {
                            app.close_update_modal(cx);
                        } else {
                            app.update_modal = Some(UpdateModalState::with_phase(
                                UpdatePhase::Error {
                                    message: e.to_string(),
                                    release: Some(release),
                                },
                            ));
                            cx.notify();
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn handle_update_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let Some(um) = self.update_modal.clone() else {
            return;
        };
        if um.closing {
            return;
        }
        match key {
            "escape" => {
                if !matches!(
                    um.phase,
                    UpdatePhase::Verifying { .. } | UpdatePhase::Installing { .. }
                ) {
                    self.close_update_modal(cx);
                }
            }
            "enter" => match um.phase {
                UpdatePhase::UpToDate { .. } => {
                    self.close_update_modal(cx);
                }
                UpdatePhase::Available {
                    release,
                    target_issue: None,
                    ..
                } => {
                    self.start_update_install(release, cx);
                }
                UpdatePhase::Available {
                    release,
                    target_issue: Some(_),
                    ..
                } => {
                    crate::url_handler::open_url_in_browser(&release.html_url, false);
                    self.close_update_modal(cx);
                }
                _ => {}
            },
            _ => {}
        }
    }

    pub fn open_theme_modal(&mut self, cx: &mut Context<Self>) {
        self.help_mode = false;
        self.palette = None;
        self.theme_modal = Some(ThemeModalState::new());
        cx.notify();
    }

    pub fn apply_theme(&mut self, id: &str, close_modal: bool, cx: &mut Context<Self>) {
        let was_dark = current_theme().is_dark;
        if let Some(next) = set_theme_by_id(id) {
            if next.is_dark != was_dark {
                crate::macos_app::sync_macos_appearance(next.is_dark);
                // Re-highlight diffs when switching between Dark and Light themes
                self.patch_cache.clear();
                self.patch_cache_order.clear();
                self.patch_cache_bytes.clear();
                self.patch_cache_total_bytes = 0;
                let open_key = self.detail.as_ref().map(|v| v.pr.key());
                if let Some(key) = open_key {
                    if self.demo_mode {
                        if let Some(entry) = demo::demo_entry_map().get(&key) {
                            let mut parsed = parse_unified_diff(&entry.patch);
                            highlight_files(&mut parsed);
                            let arc = Arc::new(parsed);
                            self.cache_patch(key, arc.clone());
                            if let Some(v) = self.detail.as_mut() {
                                v.diff.files = arc;
                                v.diff.rows.clear();
                            }
                        }
                    } else {
                        self.ensure_patch_parsed(&key, cx);
                    }
                }
                if let Some(d) = self.detail.as_ref().and_then(|v| v.detail.clone()) {
                    self.queue_images(&d, false, cx);
                }
            }
            crate::macos_app::sync_native_window_materials();
            crate::app_icon::sync_app_icon_to_theme(close_modal);
            if close_modal {
                self.theme_modal = None;
            }
            cx.notify();
        }
    }

    pub fn cancel_theme_modal(&mut self, cx: &mut Context<Self>) {
        if let Some(tm) = self.theme_modal.take() {
            self.apply_theme(&tm.previous_id, false, cx);
            crate::app_icon::sync_app_icon_to_theme(true);
        }
        cx.notify();
    }

    fn handle_theme_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let key_char = event.keystroke.key_char.as_deref();

        if key == "escape" {
            let mut handled_locally = false;
            let mut preview_id: Option<&'static str> = None;
            if let Some(tm) = self.theme_modal.as_mut() {
                if tm.search_focused {
                    // First Esc exits search back to j/k navigation
                    tm.search_focused = false;
                    handled_locally = true;
                } else if !tm.input.is_empty() {
                    // If filtered while browsing, Esc clears the filter before reverting/closing
                    tm.input.clear();
                    let cur = current_theme();
                    tm.cursor = crate::theme::THEMES
                        .iter()
                        .position(|s| s.id == cur.id)
                        .unwrap_or(0);
                    preview_id = Some(crate::theme::THEMES[tm.cursor].id);
                    handled_locally = true;
                }
            }
            if handled_locally {
                if let Some(id) = preview_id {
                    self.apply_theme(id, false, cx);
                } else {
                    cx.notify();
                }
            } else {
                self.cancel_theme_modal(cx);
            }
            return;
        }
        if key == "enter" {
            let pick = self.theme_modal.as_ref().and_then(|tm| {
                let list = tm.filtered();
                list.get(tm.cursor.min(list.len().saturating_sub(1)))
                    .map(|s| s.id)
            });
            if let Some(id) = pick {
                self.apply_theme(id, true, cx);
            } else {
                self.theme_modal = None;
                cx.notify();
            }
            return;
        }

        let mut preview_id: Option<&'static str> = None;
        if let Some(tm) = self.theme_modal.as_mut() {
            let len = tm.filtered().len();
            let mut should_preview = false;
            if !tm.search_focused {
                match key {
                    "up" if !mods.platform => {
                        tm.cursor = tm.cursor.saturating_sub(1);
                        should_preview = true;
                    }
                    "down" if !mods.platform => {
                        if len > 0 {
                            tm.cursor = (tm.cursor + 1).min(len - 1);
                        }
                        should_preview = true;
                    }
                    "k" | "p" if mods.control => {
                        tm.cursor = tm.cursor.saturating_sub(1);
                        should_preview = true;
                    }
                    "j" | "n" if mods.control => {
                        if len > 0 {
                            tm.cursor = (tm.cursor + 1).min(len - 1);
                        }
                        should_preview = true;
                    }
                    _ if !mods.control && !mods.platform && !mods.alt => match key_char {
                        Some("j") => {
                            if len > 0 {
                                tm.cursor = (tm.cursor + 1).min(len - 1);
                            }
                            should_preview = true;
                        }
                        Some("k") => {
                            tm.cursor = tm.cursor.saturating_sub(1);
                            should_preview = true;
                        }
                        Some("g") => {
                            tm.cursor = 0;
                            should_preview = true;
                        }
                        Some("G") => {
                            if len > 0 {
                                tm.cursor = len - 1;
                            }
                            should_preview = true;
                        }
                        Some("/") => {
                            tm.search_focused = true;
                            tm.input.move_to_end();
                        }
                        _ => {}
                    },
                    _ => {}
                }
            } else {
                match key {
                    "up" if !mods.platform => {
                        tm.cursor = tm.cursor.saturating_sub(1);
                        should_preview = true;
                    }
                    "down" if !mods.platform => {
                        if len > 0 {
                            tm.cursor = (tm.cursor + 1).min(len - 1);
                        }
                        should_preview = true;
                    }
                    "k" | "p" if mods.control => {
                        tm.cursor = tm.cursor.saturating_sub(1);
                        should_preview = true;
                    }
                    "j" | "n" if mods.control => {
                        if len > 0 {
                            tm.cursor = (tm.cursor + 1).min(len - 1);
                        }
                        should_preview = true;
                    }
                    _ => {
                        let outcome = tm.input.handle_key(
                            key,
                            key_char,
                            mods,
                            || cx.read_from_clipboard().and_then(|c| c.text()),
                            |text| cx.write_to_clipboard(ClipboardItem::new_string(text)),
                        );
                        if outcome == KeyOutcome::Changed {
                            tm.cursor = 0;
                            should_preview = true;
                        }
                    }
                }
            }
            if should_preview {
                let list = tm.filtered();
                if !list.is_empty() {
                    tm.cursor = tm.cursor.min(list.len() - 1);
                    preview_id = Some(list[tm.cursor].id);
                }
            }
        }
        if let Some(id) = preview_id {
            self.apply_theme(id, false, cx);
        } else {
            cx.notify();
        }
    }

    pub fn open_font_modal(&mut self, target: FontTarget, cx: &mut Context<Self>) {
        crate::fonts::ensure_catalog_loaded(cx);
        self.help_mode = false;
        self.palette = None;
        self.theme_modal = None;
        self.font_modal = Some(FontModalState::new(target));
        cx.notify();
    }

    pub fn switch_font_modal_target(&mut self, target: FontTarget, cx: &mut Context<Self>) {
        if let Some(fm) = self.font_modal.as_mut() {
            if fm.target == target {
                return;
            }
            fm.target = target;
            fm.input.clear();
            fm.search_focused = false;
            fm.sync_cursor_to_active();
            cx.notify();
        }
    }

    pub fn apply_font_selection(
        &mut self,
        target: FontTarget,
        id: &str,
        commit_and_close: bool,
        cx: &mut Context<Self>,
    ) {
        let applied = match target {
            FontTarget::Code => crate::fonts::set_code_font(id, commit_and_close),
            FontTarget::Ui => crate::fonts::set_ui_font(id, commit_and_close),
        };
        if let Some(opt) = applied {
            if commit_and_close {
                let kind_label = match target {
                    FontTarget::Code => "Code font",
                    FontTarget::Ui => "Interface font",
                };
                self.action_status = Some(format!("{kind_label}: {}", opt.name));
                self.font_modal = None;
            }
            cx.notify();
        }
    }

    pub fn cancel_font_modal(&mut self, cx: &mut Context<Self>) {
        if let Some(fm) = self.font_modal.take() {
            let _ = crate::fonts::set_code_font(&fm.previous_code_id, false);
            let _ = crate::fonts::set_ui_font(&fm.previous_ui_id, false);
        }
        cx.notify();
    }

    fn handle_font_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let key_char = event.keystroke.key_char.as_deref();

        if key == "escape" {
            let mut handled_locally = false;
            let mut preview: Option<(FontTarget, String)> = None;
            if let Some(fm) = self.font_modal.as_mut() {
                if fm.search_focused {
                    fm.search_focused = false;
                    handled_locally = true;
                } else if !fm.input.is_empty() {
                    fm.input.clear();
                    fm.sync_cursor_to_active();
                    let list = fm.filtered();
                    if let Some(cur) = list.get(fm.cursor) {
                        preview = Some((fm.target, cur.id.clone()));
                    }
                    handled_locally = true;
                }
            }
            if handled_locally {
                if let Some((target, id)) = preview {
                    self.apply_font_selection(target, &id, false, cx);
                } else {
                    cx.notify();
                }
            } else {
                self.cancel_font_modal(cx);
            }
            return;
        }

        if key == "tab" {
            let next = self.font_modal.as_ref().map(|fm| match fm.target {
                FontTarget::Code => FontTarget::Ui,
                FontTarget::Ui => FontTarget::Code,
            });
            if let Some(tgt) = next {
                self.switch_font_modal_target(tgt, cx);
            }
            return;
        }

        if key == "enter" {
            let pick = self.font_modal.as_ref().and_then(|fm| {
                let list = fm.filtered();
                list.get(fm.cursor.min(list.len().saturating_sub(1)))
                    .map(|o| (fm.target, o.id.clone()))
            });
            if let Some((target, id)) = pick {
                // Persist both targets in case user previewed the other tab too
                if let Some(fm) = self.font_modal.as_ref() {
                    match target {
                        FontTarget::Code => {
                            let cur_ui = crate::fonts::current_ui_font_id();
                            if cur_ui != fm.previous_ui_id {
                                let _ = crate::fonts::set_ui_font(&cur_ui, true);
                            }
                        }
                        FontTarget::Ui => {
                            let cur_code = crate::fonts::current_code_font_id();
                            if cur_code != fm.previous_code_id {
                                let _ = crate::fonts::set_code_font(&cur_code, true);
                            }
                        }
                    }
                }
                self.apply_font_selection(target, &id, true, cx);
            } else {
                self.font_modal = None;
                cx.notify();
            }
            return;
        }

        let mut preview: Option<(FontTarget, String)> = None;
        if let Some(fm) = self.font_modal.as_mut() {
            let len = fm.filtered().len();
            let mut should_preview = false;
            if !fm.search_focused {
                match key {
                    "up" if !mods.platform => {
                        fm.cursor = fm.cursor.saturating_sub(1);
                        should_preview = true;
                    }
                    "down" if !mods.platform => {
                        if len > 0 {
                            fm.cursor = (fm.cursor + 1).min(len - 1);
                        }
                        should_preview = true;
                    }
                    "k" | "p" if mods.control => {
                        fm.cursor = fm.cursor.saturating_sub(1);
                        should_preview = true;
                    }
                    "j" | "n" if mods.control => {
                        if len > 0 {
                            fm.cursor = (fm.cursor + 1).min(len - 1);
                        }
                        should_preview = true;
                    }
                    _ if !mods.control && !mods.platform && !mods.alt => match key_char {
                        Some("j") => {
                            if len > 0 {
                                fm.cursor = (fm.cursor + 1).min(len - 1);
                            }
                            should_preview = true;
                        }
                        Some("k") => {
                            fm.cursor = fm.cursor.saturating_sub(1);
                            should_preview = true;
                        }
                        Some("g") => {
                            fm.cursor = 0;
                            should_preview = true;
                        }
                        Some("G") => {
                            if len > 0 {
                                fm.cursor = len - 1;
                            }
                            should_preview = true;
                        }
                        Some("/") => {
                            fm.search_focused = true;
                            fm.input.move_to_end();
                        }
                        _ => {}
                    },
                    _ => {}
                }
            } else {
                match key {
                    "up" if !mods.platform => {
                        fm.cursor = fm.cursor.saturating_sub(1);
                        should_preview = true;
                    }
                    "down" if !mods.platform => {
                        if len > 0 {
                            fm.cursor = (fm.cursor + 1).min(len - 1);
                        }
                        should_preview = true;
                    }
                    "k" | "p" if mods.control => {
                        fm.cursor = fm.cursor.saturating_sub(1);
                        should_preview = true;
                    }
                    "j" | "n" if mods.control => {
                        if len > 0 {
                            fm.cursor = (fm.cursor + 1).min(len - 1);
                        }
                        should_preview = true;
                    }
                    _ => {
                        let outcome = fm.input.handle_key(
                            key,
                            key_char,
                            mods,
                            || cx.read_from_clipboard().and_then(|c| c.text()),
                            |text| cx.write_to_clipboard(ClipboardItem::new_string(text)),
                        );
                        if outcome == KeyOutcome::Changed {
                            fm.cursor = 0;
                            should_preview = true;
                        }
                    }
                }
            }
            if should_preview {
                let target = fm.target;
                let picked = {
                    let list = fm.filtered();
                    if list.is_empty() {
                        None
                    } else {
                        let idx = fm.cursor.min(list.len() - 1);
                        Some((idx, list[idx].id.clone()))
                    }
                };
                if let Some((idx, id)) = picked {
                    fm.cursor = idx;
                    preview = Some((target, id));
                }
            }
        }
        if let Some((target, id)) = preview {
            self.apply_font_selection(target, &id, false, cx);
        } else {
            cx.notify();
        }
    }

    fn handle_palette_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let key_char = event.keystroke.key_char.as_deref();
        let items = build_palette_items(
            self,
            self.palette
                .as_ref()
                .map(|p| p.input.as_str())
                .unwrap_or(""),
        );

        if key == "escape" || ((mods.control || mods.platform) && key == "k") {
            self.palette = None;
            cx.notify();
            return;
        }
        if key == "enter" {
            let cursor = self.palette.as_ref().map(|p| p.cursor).unwrap_or(0);
            self.palette = None;
            if let Some(it) = items.get(cursor) {
                self.run_palette_action(it.action.clone(), cx);
            } else {
                cx.notify();
            }
            return;
        }
        let Some(p) = self.palette.as_mut() else {
            return;
        };
        match key {
            "up" if !mods.platform => p.select(p.cursor.saturating_sub(1)),
            "p" if mods.control => p.select(p.cursor.saturating_sub(1)),
            "down" if !mods.platform => {
                if !items.is_empty() {
                    p.select((p.cursor + 1).min(items.len() - 1));
                }
            }
            "n" | "j" if mods.control => {
                if !items.is_empty() {
                    p.select((p.cursor + 1).min(items.len() - 1));
                }
            }
            _ => {
                if p.input.handle_key(
                    key,
                    key_char,
                    mods,
                    || cx.read_from_clipboard().and_then(|c| c.text()),
                    |text| cx.write_to_clipboard(ClipboardItem::new_string(text)),
                ) == KeyOutcome::Changed
                {
                    p.select_first();
                }
            }
        }
        cx.notify();
    }

    fn handle_merge_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let key_char = event.keystroke.key_char.as_deref();
        let pr_key = self
            .merge_modal
            .as_ref()
            .map(|m| m.pr.key())
            .unwrap_or_default();
        let detail = self.detail_cache.get(&pr_key).cloned();
        let methods = detail
            .as_deref()
            .map(allowed_merge_methods)
            .unwrap_or_default();

        match key {
            "escape" => {
                self.merge_modal = None;
                cx.notify();
                return;
            }
            "enter" => {
                self.confirm_merge(cx);
                return;
            }
            "up" | "down" => {
                if let Some(m) = self.merge_modal.as_mut()
                    && !methods.is_empty()
                {
                    let cur = m
                        .selected_method(detail.as_deref())
                        .and_then(|sel| methods.iter().position(|mm| mm.id == sel.id))
                        .unwrap_or(0);
                    let next = if key == "up" {
                        cur.saturating_sub(1)
                    } else {
                        (cur + 1).min(methods.len() - 1)
                    };
                    m.method = methods[next].id.to_string();
                }
                cx.notify();
                return;
            }
            _ => {}
        }

        match key_char {
            Some("q") | Some("n") => self.merge_modal = None,
            Some("y") => {
                self.confirm_merge(cx);
                return;
            }
            Some("k") | Some("j") => {
                if let Some(m) = self.merge_modal.as_mut()
                    && !methods.is_empty()
                {
                    let cur = m
                        .selected_method(detail.as_deref())
                        .and_then(|sel| methods.iter().position(|mm| mm.id == sel.id))
                        .unwrap_or(0);
                    let next = if key_char == Some("k") {
                        cur.saturating_sub(1)
                    } else {
                        (cur + 1).min(methods.len() - 1)
                    };
                    m.method = methods[next].id.to_string();
                }
            }
            Some("b") => {
                if let Some(m) = self.merge_modal.as_mut() {
                    m.delete_branch = !m.delete_branch;
                }
            }
            Some("a") => {
                if let Some(m) = self.merge_modal.as_mut() {
                    m.auto = !m.auto;
                    if m.auto {
                        m.admin = false;
                    }
                }
            }
            Some("!") => {
                if detail.as_ref().is_some_and(|d| d.viewer_can_merge_as_admin)
                    && let Some(m) = self.merge_modal.as_mut()
                {
                    m.admin = !m.admin;
                    if m.admin {
                        m.auto = false;
                    }
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn handle_confirm_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let key_char = event.keystroke.key_char.as_deref();
        if key == "enter" || matches!(key_char, Some("y") | Some("Y")) {
            self.execute_confirm(cx);
        } else if key == "escape" || matches!(key_char, Some("n") | Some("N") | Some("q")) {
            self.confirm_modal = None;
            cx.notify();
        }
    }

    fn handle_comment_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let key_char = event.keystroke.key_char.as_deref();

        if (mods.control && key == "s") || ((mods.platform || mods.alt) && key == "enter") {
            self.submit_comment_modal(cx);
            return;
        }

        if let Some(cm) = self.comment_modal.as_mut()
            && !cm.matches.is_empty()
        {
            match key {
                "tab" | "enter" => {
                    cm.accept_mention();
                    cx.notify();
                    return;
                }
                "up" => {
                    cm.pick = cm.pick.saturating_sub(1);
                    cx.notify();
                    return;
                }
                "down" => {
                    cm.pick = (cm.pick + 1).min(cm.matches.len() - 1);
                    cx.notify();
                    return;
                }
                "escape" => {
                    cm.matches.clear();
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }

        if key == "escape" {
            self.dismiss_comment_saving_draft(cx);
            return;
        }
        let Some(cm) = self.comment_modal.as_mut() else {
            return;
        };
        if key == "enter" {
            cm.input.insert_str("\n");
        } else {
            cm.input.handle_key(
                key,
                key_char,
                mods,
                || cx.read_from_clipboard().and_then(|c| c.text()),
                |text| cx.write_to_clipboard(ClipboardItem::new_string(text)),
            );
        }
        cm.refresh_mentions();
        cx.notify();
    }

    fn handle_picker_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let key_char = event.keystroke.key_char.as_deref();

        if key == "escape" {
            self.picker_modal = None;
            cx.notify();
            return;
        }
        if key == "enter" {
            self.save_picker_modal(cx);
            return;
        }
        let Some(pk) = self.picker_modal.as_mut() else {
            return;
        };
        let vis = pk.visible();
        match key {
            "up" if !mods.platform => pk.cursor = pk.cursor.saturating_sub(1),
            "p" if mods.control => pk.cursor = pk.cursor.saturating_sub(1),
            "down" if !mods.platform => {
                if !vis.is_empty() {
                    pk.cursor = (pk.cursor + 1).min(vis.len() - 1);
                }
            }
            "n" | "j" if mods.control => {
                if !vis.is_empty() {
                    pk.cursor = (pk.cursor + 1).min(vis.len() - 1);
                }
            }
            "tab" => {
                if let Some(c) = vis.get(pk.cursor)
                    && !pk.selected.remove(&c.id)
                {
                    pk.selected.insert(c.id.clone());
                }
            }
            "space" if pk.input.is_empty() => {
                if let Some(c) = vis.get(pk.cursor)
                    && !pk.selected.remove(&c.id)
                {
                    pk.selected.insert(c.id.clone());
                }
            }
            _ => {
                if pk.input.handle_key(
                    key,
                    key_char,
                    mods,
                    || cx.read_from_clipboard().and_then(|c| c.text()),
                    |text| cx.write_to_clipboard(ClipboardItem::new_string(text)),
                ) == KeyOutcome::Changed
                {
                    pk.cursor = 0;
                }
            }
        }
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_editing = self.active_input_id().is_some();
        self.route_key(event, window, cx);
        let input = self.active_text_input();
        // Text goes on to the system, which inserts it through `EntityInputHandler`. Any other
        // key stops here, or the one that opens a field would also be typed into it.
        let is_text = input.is_some_and(TextInputState::take_awaiting_text);
        let key = event.keystroke.key.as_str();
        let menu_key = event.keystroke.modifiers.platform && !is_text_nav_key(key);
        if !is_text && !menu_key && (was_editing || input.is_some()) {
            cx.stop_propagation();
        }
    }

    fn route_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let key_char = event.keystroke.key_char.as_deref();
        self.note_user_activity(cx);

        if mods.control && key == "c" && self.active_input_id().is_none() {
            cx.quit();
            return;
        }
        let any_text_input_active = self.active_input_id().is_some();

        // Let macOS Command shortcuts (Cmd+H, Cmd+Q, Cmd+W, Cmd+M, Cmd+N, Cmd+K, Cmd+,, Cmd+R,
        // Cmd+F, Cmd+A/C/X/V/Z/Shift+Z) flow cleanly to GPUI's menu & action keymap —
        // while routing Command text-navigation & deletion keys (Cmd+Backspace, Cmd+Left/Right/Up/Down,
        // Cmd+Home/End) directly to the focused TextInputState!
        if mods.platform {
            if key == "enter" && self.comment_modal.is_some() {
                self.submit_comment_modal(cx);
                return;
            }
            if key == "enter" && self.feedback_modal.is_some() {
                self.submit_feedback(cx);
                return;
            }
            if key == "enter"
                && self.active_input_id() == Some(InputId::ThreadReply)
                && let Some((_, thread)) = self.reply_thread()
            {
                self.send_reply(&thread, cx);
                return;
            }
            if !(any_text_input_active && is_text_nav_key(key)) {
                return;
            }
        }

        if self.palette.is_some() {
            self.handle_palette_key(event, cx);
            return;
        }
        if self.merge_modal.is_some() {
            self.handle_merge_key(event, cx);
            return;
        }
        if self.confirm_modal.is_some() {
            self.handle_confirm_key(event, cx);
            return;
        }
        if self.comment_modal.is_some() {
            self.handle_comment_key(event, cx);
            return;
        }
        if self.picker_modal.is_some() {
            self.handle_picker_key(event, cx);
            return;
        }
        if self.theme_modal.is_some() {
            self.handle_theme_key(event, cx);
            return;
        }
        if self.font_modal.is_some() {
            self.handle_font_key(event, cx);
            return;
        }
        if self.feedback_modal.is_some() {
            self.handle_feedback_key(event, cx);
            return;
        }
        if self.update_modal.is_some() {
            self.handle_update_key(event, cx);
            return;
        }
        if self.extension_modal.is_some() {
            if key == "escape" {
                self.extension_modal = None;
                cx.notify();
            }
            return;
        }

        // Ctrl+K / Cmd+K opens Command Palette when not typing in a text prompt
        if (mods.control || mods.platform) && key == "k" && !any_text_input_active {
            self.open_palette(cx);
            return;
        }
        if !any_text_input_active
            && !mods.control
            && !mods.platform
            && !mods.alt
            && key_char == Some("t")
            && self
                .detail
                .as_ref()
                .and_then(|v| v.gallery.as_ref())
                .is_none()
        {
            self.open_theme_modal(cx);
            return;
        }

        if self.help_mode {
            if key == "escape" {
                if !self.help_input.is_empty() {
                    self.help_input.clear();
                } else {
                    self.help_mode = false;
                }
                cx.notify();
                return;
            }
            if key_char == Some("?") && self.help_input.is_empty() {
                self.help_mode = false;
                cx.notify();
                return;
            }
            if self
                .help_input
                .handle_key(
                    key,
                    key_char,
                    mods,
                    || cx.read_from_clipboard().and_then(|c| c.text()),
                    |text| cx.write_to_clipboard(ClipboardItem::new_string(text)),
                )
                .handled()
            {
                cx.notify();
            }
            return;
        }

        if self.detail_open {
            self.handle_detail_key_down(event, cx);
            return;
        }

        // List filter input mode
        if self.filter_mode {
            match key {
                "escape" => {
                    if !self.filter_input.is_empty() {
                        self.filter_input.clear();
                        self.sync_filter_from_input();
                    } else {
                        self.filter_mode = false;
                    }
                    cx.notify();
                }
                "enter" => {
                    self.filter_mode = false;
                    cx.notify();
                }
                _ => {
                    let outcome = self.filter_input.handle_key(
                        key,
                        key_char,
                        mods,
                        || cx.read_from_clipboard().and_then(|c| c.text()),
                        |text| cx.write_to_clipboard(ClipboardItem::new_string(text)),
                    );
                    if outcome == KeyOutcome::Changed {
                        self.sync_filter_from_input();
                    }
                    if outcome.handled() {
                        cx.notify();
                    }
                }
            }
            return;
        }

        // Split preview scroll keys
        if self.preview_on && mods.control && (key == "d" || key == "u") {
            let cur = self.preview_scroll.offset();
            let dy = if key == "d" { 260.0 } else { -260.0 };
            let next_y = (cur.y.as_f32() - dy).min(0.0);
            self.preview_scroll
                .set_offset(gpui::point(cur.x, gpui::px(next_y)));
            cx.notify();
            return;
        }

        match key_char {
            Some("s") if !mods.control && !mods.platform => {
                self.cycle_status_filter(1, cx);
                return;
            }
            Some("S") if !mods.control && !mods.platform => {
                self.cycle_status_filter(-1, cx);
                return;
            }
            Some("p") if !mods.control && !mods.platform => {
                self.cycle_repo_filter(1, cx);
                return;
            }
            Some("P") if !mods.control && !mods.platform => {
                self.cycle_repo_filter(-1, cx);
                return;
            }
            _ => {}
        }

        self.action_status = None;

        if key == "escape" {
            if self.preview_on {
                self.set_preview(false, cx);
            } else if self.filter.is_active() {
                self.clear_all_filters(cx);
            }
            return;
        }

        match key {
            "up" => {
                self.move_cursor(-1, cx);
                return;
            }
            "down" => {
                self.move_cursor(1, cx);
                return;
            }
            "enter" => {
                self.open_selected_pr(false, cx);
                return;
            }
            "space" => {
                self.toggle_preview(cx);
                return;
            }
            _ => {}
        }

        if mods.control || mods.platform {
            return;
        }

        match key_char {
            Some("j") => self.move_cursor(1, cx),
            Some("k") => self.move_cursor(-1, cx),
            Some("g") => self.select_row(0, cx),
            Some("G") => {
                if !self.filtered.is_empty() {
                    self.select_row(self.filtered.len() - 1, cx);
                }
            }
            Some("/") => {
                self.focus_search_input(cx);
            }
            Some("?") => {
                self.help_mode = true;
                self.help_input.clear();
                self.help_scroll
                    .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
                cx.notify();
            }
            Some("a") => self.toggle_my_prs(cx),
            Some("r") => self.toggle_my_reviews(cx),
            Some("R") => self.start_refresh(cx),
            Some("v") => self.open_selected_pr(false, cx),
            Some("d") => self.open_selected_pr(true, cx),
            Some("m") => {
                if let Some(pr) = self.current_pr() {
                    self.open_merge_modal(pr, cx);
                }
            }
            Some("A") => {
                if let Some(pr) = self.current_pr() {
                    self.open_confirm_modal("approve", pr, cx);
                }
            }
            Some("D") => {
                if let Some(pr) = self.current_pr() {
                    self.open_comment_modal("request-changes", pr, cx);
                }
            }
            Some("M") => {
                if let Some(pr) = self.current_pr() {
                    self.open_comment_modal("comment", pr, cx);
                }
            }
            Some("W") => {
                if let Some(pr) = self.current_pr() {
                    let act = if pr.is_draft { "ready" } else { "draft" };
                    self.open_confirm_modal(act, pr, cx);
                }
            }
            Some("X") => {
                if let Some(pr) = self.current_pr() {
                    self.open_confirm_modal("close", pr, cx);
                }
            }
            Some("o") => {
                if let Some(pr) = self.current_pr() {
                    self.open_in_browser(&pr);
                    self.action_status = Some(format!("Opened PR #{} in browser", pr.number));
                    cx.notify();
                }
            }
            Some("O") => {
                let prs = self.filtered.clone();
                let n = prs.len();
                for pr in &prs {
                    self.open_in_browser(pr);
                }
                self.action_status = Some(format!("Opened {n} PRs in browser"));
                cx.notify();
            }
            Some("e") => {
                if let Some(pr) = self.current_pr() {
                    self.open_pr_in(pr, None, cx);
                }
            }
            Some("c") => self.copy_current_pr_link(cx),
            _ => {}
        }
    }
}

/// Keys that edit or move through text while ⌘ is held; the menu gets the rest.
fn is_text_nav_key(key: &str) -> bool {
    matches!(
        key,
        "backspace" | "delete" | "left" | "right" | "up" | "down" | "home" | "end"
    )
}

/// How macOS types into the active text field: plain keys, held-key accents, dead keys, input
/// methods, dictation and the emoji panel. Offsets are in UTF-16 units.
impl gpui::EntityInputHandler for SupApp {
    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        adjusted: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let input = self.active_text_input()?;
        let r = input.range_of_utf16(&range);
        *adjusted = Some(input.to_utf16(r.start)..input.to_utf16(r.end));
        input.text.get(r).map(str::to_string)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<gpui::UTF16Selection> {
        let input = self.active_text_input()?;
        let r = input.selection();
        Some(gpui::UTF16Selection {
            range: input.to_utf16(r.start)..input.to_utf16(r.end),
            reversed: input.cursor < input.anchor,
        })
    }

    fn marked_text_range(
        &self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        let input = self.active_text_input()?;
        let r = input.marked.clone()?;
        Some(input.to_utf16(r.start)..input.to_utf16(r.end))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.active_text_input_mut() {
            input.marked = None;
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_active_input(cx, |input| input.system_insert(range, text));
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        selected: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_active_input(cx, |input| {
            input.system_mark(range, text, selected);
            true
        });
    }

    fn bounds_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<gpui::Bounds<gpui::Pixels>> {
        let input = self.active_text_input()?;
        Some(input.screen_bounds(input.range_of_utf16(&range)))
    }

    fn character_index_for_point(
        &mut self,
        pos: gpui::Point<gpui::Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let input = self.active_text_input()?;
        Some(input.to_utf16(input.index_at(pos)))
    }

    fn set_selected_text_range(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(input) = self.active_text_input_mut() {
            input.select_utf16(&range);
            cx.notify();
        }
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.active_input_id().is_some()
    }
}

impl Focusable for SupApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SupApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.dropped_images.is_empty() {
            for img in self.dropped_images.drain(..) {
                let _ = window.drop_image(img);
            }
        }
        for img in crate::assets::drain_dropped_logo_images() {
            let _ = window.drop_image(img);
        }
        let active_now = window.is_window_active();
        if active_now && !self.focus_handle.is_focused(window) {
            window.focus(&self.focus_handle, cx);
        }
        // Keep power/visibility flags synced even if an OS state change precedes observer delivery.
        let visible_now = window.is_visible();
        if active_now != self.was_window_active || visible_now != self.window_visible {
            self.on_window_power_state_changed(window, cx);
        }

        // Refilled as this frame prepaints.
        self.images_on_screen.urls.borrow_mut().clear();
        self.images_on_screen.app = Some(cx.weak_entity());
        let stage = self.step_stage_spring(window);
        self.step_star_bursts(window);
        let main_view = if stage >= 1.999 && self.detail_open && self.detail.is_some() {
            pr_view::render_pr_view(self, window, cx)
        } else {
            list_view::render_list_screen(self, stage, window, cx)
        };

        let mut root = div()
            .id("sup-root")
            .size_full()
            .relative()
            .font_family(crate::fonts::ui_font_family())
            .track_focus(&self.focus_handle)
            .on_action(
                cx.listener(|_, _: &crate::macos_app::CloseWindow, window, _| {
                    window.remove_window();
                }),
            )
            .on_action(
                cx.listener(|_, _: &crate::macos_app::MinimizeWindow, window, _| {
                    window.minimize_window();
                }),
            )
            .on_action(
                cx.listener(|_, _: &crate::macos_app::ZoomWindow, window, _| {
                    window.zoom_window();
                }),
            )
            .on_action(
                cx.listener(|_, _: &crate::macos_app::ToggleFullScreen, window, _| {
                    window.toggle_fullscreen();
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::macos_app::RefreshPrs, _, cx| {
                    if this.detail_open {
                        this.reload_detail(cx);
                    } else {
                        this.start_refresh(cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::macos_app::OpenCommandPalette, _, cx| {
                    if this.palette.is_some() {
                        this.palette = None;
                        cx.notify();
                    } else {
                        this.open_palette(cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::macos_app::OpenThemePicker, _, cx| {
                    if this.theme_modal.is_some() {
                        this.cancel_theme_modal(cx);
                    } else {
                        this.open_theme_modal(cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::macos_app::OpenFontPicker, _, cx| {
                    if this.font_modal.is_some() {
                        this.cancel_font_modal(cx);
                    } else {
                        this.open_font_modal(FontTarget::Code, cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::macos_app::OpenBrowserExtension, _, cx| {
                    this.open_extension_modal(cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::macos_app::SendFeedback, _, cx| {
                    this.open_feedback_modal(cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::macos_app::StarSupRepo, _, cx| {
                    this.star_sup_repo(cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::macos_app::CheckForUpdates, _, cx| {
                    this.open_check_for_updates(cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::macos_app::FocusSearch, _, cx| {
                    if let Some(tm) = this.theme_modal.as_mut() {
                        tm.search_focused = true;
                        tm.input.move_to_end();
                        cx.notify();
                    } else if let Some(fm) = this.font_modal.as_mut() {
                        fm.search_focused = true;
                        fm.input.move_to_end();
                        cx.notify();
                    } else if this.detail_open
                        && let Some(v) = this.detail.as_mut()
                    {
                        let existing = v
                            .search
                            .as_ref()
                            .map(|s| s.input.text.clone())
                            .unwrap_or_default();
                        v.reply_focus = None;
                        v.search = Some(DetailSearch {
                            input: TextInputState::with_text(existing),
                            typing: true,
                            match_index: 0,
                        });
                        cx.notify();
                    } else {
                        this.focus_search_input(cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::macos_app::TogglePreview, _, cx| {
                    if !this.detail_open {
                        this.toggle_preview(cx);
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &crate::macos_app::FilterAll, _, cx| {
                if !this.detail_open {
                    this.filter.author_filter.clear();
                    this.apply_filter(true);
                    cx.notify();
                }
            }))
            .on_action(
                cx.listener(|this, _: &crate::macos_app::FilterMine, _, cx| {
                    if !this.detail_open {
                        this.toggle_my_prs(cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::macos_app::FilterReviews, _, cx| {
                    if !this.detail_open {
                        this.toggle_my_reviews(cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::macos_app::ToggleShortcuts, _, cx| {
                    this.help_mode = !this.help_mode;
                    if this.help_mode {
                        this.help_input.clear();
                        this.help_scroll
                            .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
                    }
                    cx.notify();
                }),
            )
            .on_action(cx.listener(|this, _: &crate::macos_app::SelectAll, _, cx| {
                this.select_all_active_input(cx);
            }))
            .on_action(cx.listener(|this, _: &crate::macos_app::Undo, _, cx| {
                this.edit_active_input(cx, |inp| inp.undo());
            }))
            .on_action(cx.listener(|this, _: &crate::macos_app::Redo, _, cx| {
                this.edit_active_input(cx, |inp| inp.redo());
            }))
            .on_action(cx.listener(|this, _: &crate::macos_app::Cut, _, cx| {
                let mut cut_text: Option<String> = None;
                this.edit_active_input(cx, |inp| {
                    cut_text = inp.cut_selection();
                    cut_text.is_some()
                });
                if let Some(text) = cut_text {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }))
            .on_action(cx.listener(|this, _: &crate::macos_app::Copy, _, cx| {
                match this.active_text_input() {
                    Some(inp) => {
                        if let Some(sel) = inp.selected_text().map(|s| s.to_string()) {
                            cx.write_to_clipboard(ClipboardItem::new_string(sel));
                        }
                    }
                    None => this.copy_current_pr_link(cx),
                }
            }))
            .on_action(cx.listener(|this, _: &crate::macos_app::Paste, _, cx| {
                let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
                    return;
                };
                this.edit_active_input(cx, |inp| inp.insert_str(&text));
            }))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.note_user_activity(cx);
                    if this.filter_mode {
                        this.filter_mode = false;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                if !this.pointer_active {
                    this.pointer_active = true;
                    cx.notify();
                }
            }))
            .child(main_view);

        if self.help_mode {
            root = root.child(list_view::render_help_overlay(self, cx));
        }
        if let Some(p) = self.palette.clone() {
            root = root.child(modals::render_palette_modal(
                self,
                &p,
                window.viewport_size().height.as_f32(),
                cx,
            ));
        }
        if let Some(m) = self.merge_modal.clone() {
            root = root.child(modals::render_merge_modal(self, &m, cx));
        }
        if let Some(c) = self.confirm_modal.clone() {
            root = root.child(modals::render_confirm_modal(&c, cx));
        }
        if let Some(cm) = self.comment_modal.clone() {
            root = root.child(modals::render_comment_modal(&cm, cx));
        }
        if let Some(pk) = self.picker_modal.clone() {
            root = root.child(modals::render_picker_modal(self, &pk, cx));
        }
        if self.theme_modal.is_some() {
            root = root.child(modals::render_theme_modal(self, cx));
        }
        if self.font_modal.is_some() {
            root = root.child(modals::render_font_modal(self, cx));
        }
        if let Some(fm) = self.feedback_modal.clone() {
            root = root.child(modals::render_feedback_modal(self, &fm, cx));
        }
        if let Some(um) = self.update_modal.clone() {
            root = root.child(modals::render_update_modal(&um, cx));
        }
        if let Some(em) = self.extension_modal.clone() {
            root = root.child(modals::render_extension_modal(&em, cx));
        }

        let global_star_samples = star_fx::active_samples(
            &self.star_bursts,
            star_fx::StarBurstOrigin::Global,
            Instant::now(),
        );
        if !global_star_samples.is_empty() {
            let bg = current_theme().bg;
            let is_light = (0.2126 * bg.r + 0.7152 * bg.g + 0.0722 * bg.b) > 0.5;
            let win_h = window.viewport_size().height.as_f32();
            if let Some(overlay) =
                star_fx::global_star_burst_overlay(is_light, win_h, global_star_samples)
            {
                root = root.child(overlay);
            }
        }

        root
    }
}

fn preview_width_path() -> std::path::PathBuf {
    github::cache_dir().join("preview-width")
}

fn load_preview_width() -> Option<f32> {
    let text = std::fs::read_to_string(preview_width_path()).ok()?;
    text.trim().parse::<f32>().ok().filter(|w| w.is_finite())
}

fn demo_update_release() -> crate::updater::ReleaseInfo {
    crate::updater::ReleaseInfo {
        tag: "v0.6.0".into(),
        version: "0.6.0".into(),
        name: "Sup for macOS 0.6.0".into(),
        html_url: "https://github.com/superultrainc/sup/releases/tag/v0.6.0".into(),
        notes: "- Native macOS self-updating with SHA-256 and Developer ID verification\n- Lower idle power draw and faster diff syntax highlighting\n- Smooth 120Hz split preview transitions".into(),
        published_at: Some(Utc::now()),
        zip_asset_name: "Sup-0.6.0-macos-arm64.zip".into(),
        zip_download_url: "https://github.com/superultrainc/sup/releases/download/v0.6.0/Sup-0.6.0-macos-arm64.zip".into(),
        zip_size: 6_341_971,
        checksums_download_url: "https://github.com/superultrainc/sup/releases/download/v0.6.0/SHA256SUMS.txt".into(),
    }
}

fn demo_candidates() -> Vec<ReviewerCandidate> {
    vec![
        ReviewerCandidate {
            id: "aparker".into(),
            name: "Alex Parker".into(),
            team: false,
            suggested: true,
        },
        ReviewerCandidate {
            id: "kdubois".into(),
            name: "Klara Dubois".into(),
            team: false,
            suggested: true,
        },
        ReviewerCandidate {
            id: "jrivera99".into(),
            name: "Javier Rivera".into(),
            team: false,
            suggested: false,
        },
        ReviewerCandidate {
            id: "sam_patel".into(),
            name: "Sam Patel".into(),
            team: false,
            suggested: false,
        },
        ReviewerCandidate {
            id: "tnguyen-eng".into(),
            name: "Thanh Nguyen".into(),
            team: false,
            suggested: false,
        },
        ReviewerCandidate {
            id: "dwalsh".into(),
            name: "Declan Walsh".into(),
            team: false,
            suggested: false,
        },
        ReviewerCandidate {
            id: "elena-k".into(),
            name: "Elena Kovaleva".into(),
            team: false,
            suggested: false,
        },
        ReviewerCandidate {
            id: "kestrel-labs/core-audio".into(),
            name: "Core Audio".into(),
            team: true,
            suggested: false,
        },
        ReviewerCandidate {
            id: "kestrel-labs/infra".into(),
            name: "Infra".into(),
            team: true,
            suggested: false,
        },
    ]
}

fn repo_slug(pr: &PR) -> String {
    format!("{}/{}", pr.repository.owner.login, pr.repository.name)
}

fn demo_labels() -> Vec<RepoLabel> {
    [
        ("bug", "d73a4a", "Something isn't working"),
        ("documentation", "0075ca", "Changes to the docs"),
        ("enhancement", "a2eeef", "New feature or request"),
        ("good first issue", "7057ff", ""),
        ("performance", "fbca04", "Makes something faster"),
        ("security", "b60205", ""),
    ]
    .map(|(name, color, description)| RepoLabel {
        name: name.into(),
        color: color.into(),
        description: description.into(),
    })
    .into()
}

fn apply_reviewer_change_to_detail(d: &mut PrDetail, add: &[String], remove: &[String]) {
    let mut drop_set: HashSet<String> = HashSet::new();
    for id in remove {
        drop_set.insert(id.clone());
        if let Some((_, slug)) = id.split_once('/') {
            drop_set.insert(slug.to_string());
        }
    }
    d.review_requests.nodes.retain(|n| {
        let Some(r) = &n.requested_reviewer else {
            return true;
        };
        !drop_set.contains(&r.login) && (r.slug.is_empty() || !drop_set.contains(&r.slug))
    });
    for id in add {
        let rr = if let Some((_, slug)) = id.split_once('/') {
            RequestedReviewer {
                login: String::new(),
                name: slug.to_string(),
                slug: slug.to_string(),
            }
        } else {
            RequestedReviewer {
                login: id.clone(),
                name: String::new(),
                slug: String::new(),
            }
        };
        d.review_requests.nodes.push(ReviewRequest {
            requested_reviewer: Some(rr),
        });
    }
}

/// Where the row at `ix` in `old` is in `new`: the same PR, or the next one still listed if it left.
fn kept_index(old: &[PR], new: &[PR], ix: usize) -> usize {
    old.iter()
        .skip(ix)
        .find_map(|o| new.iter().position(|n| n.same(o)))
        .unwrap_or(new.len().saturating_sub(1))
}

/// How many of `rows` are still in `new`: a scroll offset that ignores rows moved by a re-sort.
fn kept_count(rows: &[PR], new: &[PR]) -> usize {
    let id = |p: &PR| {
        (
            p.number,
            p.repository.name.clone(),
            p.repository.owner.login.clone(),
        )
    };
    let new: HashSet<_> = new.iter().map(id).collect();
    rows.iter().filter(|p| new.contains(&id(p))).count()
}

/// How many PR rows from `top` show at least partly in a viewport `height` tall.
fn rows_in_view(top: gpui::ListOffset, count: usize, height: f32, glass: bool) -> usize {
    let row = |ix: usize| match glass {
        false => 38.0,
        true if ix == 0 || ix + 1 == count => 44.0,
        true => 40.0,
    };
    let mut y = -top.offset_in_item.as_f32();
    (top.item_ix..count)
        .take_while(|&ix| {
            let shows = y < height && y + row(ix) > 0.0;
            y += row(ix);
            shows
        })
        .count()
}

#[cfg(test)]
mod tests {
    #[test]
    fn rows_in_view_counts_partly_shown_rows() {
        let at = |item_ix, y: f32| gpui::ListOffset {
            item_ix,
            offset_in_item: gpui::px(y),
        };
        // 44, then 40 each, 44 last.
        assert_eq!(rows_in_view(at(0, 0.0), 10, 84.0, true), 2);
        assert_eq!(rows_in_view(at(0, 0.0), 10, 85.0, true), 3);
        assert_eq!(rows_in_view(at(0, 43.0), 10, 84.0, true), 4);
        assert_eq!(rows_in_view(at(8, 0.0), 10, 500.0, true), 2);
        assert_eq!(rows_in_view(at(0, 0.0), 10, 76.0, false), 2);
        assert_eq!(rows_in_view(at(0, 0.0), 10, 0.0, true), 0);
    }

    use super::*;

    #[test]
    fn kept_index_follows_the_pr_or_the_row_that_took_its_place() {
        let old: Vec<PR> = demo::demo_prs().into_iter().take(6).collect();
        assert_eq!(old.len(), 6);
        let without = |gone: &[usize]| -> Vec<PR> {
            (0..old.len())
                .filter(|i| !gone.contains(i))
                .map(|i| old[i].clone())
                .collect()
        };
        assert_eq!(kept_index(&old, &old, 3), 3);
        // The PR itself left: the next one now sits at its index.
        assert_eq!(kept_index(&old, &without(&[3]), 3), 3);
        assert_eq!(kept_index(&old, &without(&[3, 4]), 3), 3);
        // One above left: same PR, one row up.
        assert_eq!(kept_index(&old, &without(&[0]), 3), 2);
        // The last one left: the new last row.
        assert_eq!(kept_index(&old, &without(&[5]), 5), 4);
        assert_eq!(kept_index(&old, &[], 2), 0);

        // Scroll offset: only rows that left above it move it.
        assert_eq!(kept_count(&old[..3], &without(&[4])), 3);
        assert_eq!(kept_count(&old[..3], &without(&[0, 1])), 1);
        let mut resorted = old.clone();
        resorted.rotate_right(3);
        assert_eq!(kept_count(&old[..3], &resorted), 3);
    }
}
