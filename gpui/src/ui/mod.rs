//! Root GPUI application state, input dispatch, async GitHub refresh, PR view, and modal routing.

pub mod diff_view;
pub mod list_view;
pub mod pr_view;

use std::collections::{HashMap, HashSet};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, ClipboardItem, Context, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, ScrollHandle, ScrollStrategy, Styled,
    UniformListScrollHandle, Window, div,
};

use crate::cache::{load_cached_meta, load_cached_prs, save_cached_meta, save_cached_prs};
use crate::demo;
use crate::diffparse::{DiffFile, parse_unified_diff};
use crate::filter::FilterState;
use crate::github::{self, MetaCache, PR_REFRESH_BATCH, PrStub};
use crate::highlight::highlight_files;
use crate::images::{ImageEntry, collect_detail_images, load_render_image};
use crate::model::{PR, PrDetail, StatusKind, status_kind};
use crate::sort::{SortColumn, SortState, sort_prs};
use crate::ui::diff_view::DiffLayout;
use crate::ui::pr_view::{DetailSearch, GalleryState, PrDetailViewState, PrTab};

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
    pub list_scroll_handle: UniformListScrollHandle,

    pub filter: FilterState,
    pub filter_mode: bool,
    pub sort: SortState,

    pub loading: bool,
    pub refreshing: bool,
    pub refresh_id: u64,
    pub last_refresh: Option<Instant>,
    pub error: Option<String>,
    pub action_status: Option<String>,
    pub help_mode: bool,
    pub merging: HashMap<String, i64>,

    // Stage b & c: PR detail view, diff view, split preview, and inline image cache
    pub detail: Option<PrDetailViewState>,
    pub detail_cache: HashMap<String, PrDetail>,
    pub patch_cache: HashMap<String, Arc<Vec<DiffFile>>>,
    pub image_cache: HashMap<String, ImageEntry>,
    pub preview_on: bool,
    pub preview_scroll: ScrollHandle,
}

impl SupApp {
    pub fn new(cfg: LaunchConfig, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let mut orgs = Vec::new();
        let mut current_user = String::new();
        let mut prs = Vec::new();
        let mut loading = true;
        let mut refreshing = false;
        let mut last_refresh = None;

        if cfg.demo_mode {
            orgs = vec!["acme-corp".to_string()];
            current_user = "sarah".to_string();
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
            list_scroll_handle: UniformListScrollHandle::new(),
            filter,
            filter_mode: false,
            sort,
            loading,
            refreshing,
            refresh_id: 0,
            last_refresh,
            error: None,
            action_status: None,
            help_mode: false,
            merging: HashMap::new(),
            detail: None,
            detail_cache: HashMap::new(),
            patch_cache: HashMap::new(),
            image_cache: HashMap::new(),
            preview_on: cfg.initial_preview,
            preview_scroll: ScrollHandle::new(),
        };

        if let Some(pr) = cfg.start_pr {
            let full = app
                .prs
                .iter()
                .find(|p| p.same(&pr))
                .cloned()
                .unwrap_or(pr);
            app.open_detail(full, cfg.initial_tab, cx);
        } else if let Some(num) = cfg.initial_open_pr_number
            && let Some(pr) = app.prs.iter().find(|p| p.number == num).cloned()
        {
            app.open_detail(pr, cfg.initial_tab, cx);
        }

        if app.preview_on {
            app.ensure_preview_loaded(cx);
        }

        if !app.demo_mode {
            app.start_refresh(cx);
        }

        app
    }

    pub fn row_kind(&self, pr: &PR) -> StatusKind {
        if self.merging.contains_key(&pr.key()) {
            return StatusKind::Merging;
        }
        status_kind(pr)
    }

    pub fn current_pr(&self) -> Option<PR> {
        if let Some(v) = &self.detail {
            return Some(v.pr.clone());
        }
        self.filtered.get(self.cursor).cloned()
    }

    pub fn freshness_text(&self) -> Option<String> {
        let t = self.last_refresh?;
        let elapsed = t.elapsed();
        if elapsed < Duration::from_secs(60) {
            Some("Up to date".to_string())
        } else {
            Some(format!("Updated {}m ago", elapsed.as_secs() / 60))
        }
    }

    pub fn apply_filter(&mut self, keep_cursor: bool) {
        let prev = if keep_cursor {
            self.filtered.get(self.cursor).cloned()
        } else {
            None
        };
        self.filtered = self.filter.apply(&self.prs);
        self.cursor = 0;
        if let Some(sel) = prev
            && let Some(idx) = self.filtered.iter().position(|p| p.same(&sel))
        {
            self.cursor = idx;
        }
        if !self.filtered.is_empty() {
            self.list_scroll_handle
                .scroll_to_item(self.cursor, ScrollStrategy::Nearest);
        }
    }

    pub fn select_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.filtered.len() {
            self.cursor = ix;
            self.list_scroll_handle
                .scroll_to_item(self.cursor, ScrollStrategy::Nearest);
            if self.preview_on {
                self.preview_scroll
                    .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
                self.ensure_preview_loaded(cx);
            }
            cx.notify();
        }
    }

    pub fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.filtered.is_empty() {
            return;
        }
        let max_ix = (self.filtered.len() - 1) as isize;
        let next = (self.cursor as isize + delta).clamp(0, max_ix) as usize;
        self.select_row(next, cx);
    }

    pub fn pick_sort(&mut self, col: SortColumn, cx: &mut Context<Self>) {
        self.sort.pick(col);
        sort_prs(&mut self.prs, self.sort);
        self.apply_filter(true);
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
        self.filter.clear_all();
        self.apply_filter(false);
        cx.notify();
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

    pub fn open_detail(&mut self, pr: PR, tab: PrTab, cx: &mut Context<Self>) {
        let key = pr.key();
        let mut detail = self.detail_cache.get(&key).cloned();
        let mut files = self.patch_cache.get(&key).cloned();
        let mut loading = false;
        let mut diff_loading = false;

        if self.demo_mode {
            if let Some(entry) = demo::demo_entry_map().get(&key) {
                if detail.is_none() {
                    detail = Some(entry.detail.clone());
                    self.detail_cache.insert(key.clone(), entry.detail.clone());
                }
                if files.is_none() {
                    let mut parsed = parse_unified_diff(&entry.patch);
                    highlight_files(&mut parsed);
                    let arc = Arc::new(parsed);
                    self.patch_cache.insert(key.clone(), arc.clone());
                    files = Some(arc);
                }
            }
        } else {
            loading = true;
            diff_loading = files.is_none();
        }

        if let Some(d) = &detail {
            self.queue_images(d, false, cx);
        }

        let mut view = PrDetailViewState::new(pr.clone(), detail, loading, files, diff_loading, tab);
        if let Ok(lay) = std::env::var("SUP_DIFF_LAYOUT") {
            match lay.to_lowercase().as_str() {
                "split" => view.diff.layout = DiffLayout::Split,
                "unified" => view.diff.layout = DiffLayout::Unified,
                _ => {}
            }
        }
        self.detail = Some(view);
        self.action_status = None;
        cx.notify();

        if !self.demo_mode {
            self.fetch_detail_async(pr.clone(), cx);
            if diff_loading {
                self.fetch_patch_async(pr, cx);
            }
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
            let detail_ref = v.detail.clone();
            v.diff.rebuild_rows(detail_ref.as_ref(), split);
            v.diff.jump_to_file(file_idx);
            cx.notify();
        }
    }

    fn fetch_patch_async(&mut self, pr: PR, cx: &mut Context<Self>) {
        let key = pr.key();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let patch = github::fetch_pr_patch(&pr)?;
                    let mut parsed = parse_unified_diff(&patch);
                    highlight_files(&mut parsed);
                    Ok::<Arc<Vec<DiffFile>>, anyhow::Error>(Arc::new(parsed))
                })
                .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok(arc) => {
                    app.patch_cache.insert(key.clone(), arc.clone());
                    if let Some(v) = app.detail.as_mut()
                        && v.pr.key() == key
                    {
                        v.diff.files = arc;
                        v.diff.loading = false;
                        v.diff.err = None;
                        v.diff.rows.clear();
                    }
                    cx.notify();
                }
                Err(e) => {
                    if let Some(v) = app.detail.as_mut()
                        && v.pr.key() == key
                    {
                        v.diff.loading = false;
                        v.diff.err = Some(e.to_string());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn close_detail(&mut self, cx: &mut Context<Self>) {
        self.detail = None;
        self.action_status = None;
        cx.notify();
    }

    pub fn set_detail_tab(&mut self, tab: PrTab, cx: &mut Context<Self>) {
        if let Some(v) = self.detail.as_mut() {
            v.tab = tab;
            cx.notify();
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
            self.queue_images(&d, false, cx);
            return;
        }
        if self.demo_mode {
            if let Some(entry) = demo::demo_entry_map().get(&key) {
                let d = entry.detail.clone();
                self.detail_cache.insert(key, d.clone());
                self.queue_images(&d, false, cx);
                cx.notify();
            }
            return;
        }
        self.fetch_detail_async(pr, cx);
    }

    fn fetch_detail_async(&mut self, pr: PR, cx: &mut Context<Self>) {
        let key = pr.key();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { github::fetch_pr_detail(&pr) })
                .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok((detail, _raw)) => {
                    app.detail_cache.insert(key.clone(), detail.clone());
                    app.queue_images(&detail, true, cx);
                    if let Some(v) = app.detail.as_mut()
                        && v.pr.key() == key
                    {
                        v.detail = Some(detail);
                        v.loading = false;
                        v.err = None;
                        v.diff.rows.clear();
                    }
                    cx.notify();
                }
                Err(e) => {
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
        for job in jobs {
            if let Some(entry) = self.image_cache.get(&job.key) {
                match entry {
                    ImageEntry::Ready(_) | ImageEntry::Loading => continue,
                    ImageEntry::Failed(_) if !retry_failed => continue,
                    ImageEntry::Failed(_) => {}
                }
            }
            if job.key.starts_with("demo:") || job.download_url.starts_with("demo:") {
                let entry = match load_render_image(&job.key, &job.download_url) {
                    Ok(loaded) => ImageEntry::Ready(loaded),
                    Err(e) => ImageEntry::Failed(e.to_string()),
                };
                self.image_cache.insert(job.key, entry);
                continue;
            }
            self.image_cache
                .insert(job.key.clone(), ImageEntry::Loading);
            let key = job.key.clone();
            let dl = job.download_url.clone();
            cx.spawn(async move |this, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { load_render_image(&key, &dl) })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    let entry = match res {
                        Ok(loaded) => ImageEntry::Ready(loaded),
                        Err(e) => ImageEntry::Failed(e.to_string()),
                    };
                    app.image_cache.insert(job.key, entry);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub fn open_gallery_at(&mut self, target_url: &str, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.as_ref().and_then(|v| v.detail.as_ref()) else {
            return;
        };
        let jobs = collect_detail_images(detail);
        if jobs.is_empty() {
            return;
        }
        let images: Vec<(String, String)> = jobs.into_iter().map(|j| (j.key, j.alt)).collect();
        let index = images
            .iter()
            .position(|(k, _)| k == target_url)
            .unwrap_or(0);
        if let Some(v) = self.detail.as_mut() {
            v.gallery = Some(GalleryState { images, index });
            cx.notify();
        }
    }

    pub fn open_gallery(&mut self, cx: &mut Context<Self>) {
        self.open_gallery_at("", cx);
    }

    pub fn open_in_browser(&mut self, pr: &PR) {
        let _ = Command::new("open").args(["-g", &pr.url()]).spawn();
    }

    pub fn copy_current_pr_link(&mut self, cx: &mut Context<Self>) {
        if let Some(pr) = self.current_pr() {
            cx.write_to_clipboard(ClipboardItem::new_string(pr.url()));
            self.action_status = Some(format!("Copied PR #{} link", pr.number));
            cx.notify();
        }
    }

    pub fn start_refresh(&mut self, cx: &mut Context<Self>) {
        if self.demo_mode {
            self.prs = demo::demo_prs();
            sort_prs(&mut self.prs, self.sort);
            self.filter.sync_repo_list(&self.prs);
            self.apply_filter(true);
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
            let viewer_res = cx
                .background_executor()
                .spawn(async move {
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

            let discover_res = cx
                .background_executor()
                .spawn(async move {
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
                }

                sort_prs(&mut app.prs, app.sort);
                app.filter.sync_repo_list(&app.prs);
                app.apply_filter(true);
                if !app.prs.is_empty() {
                    app.loading = false;
                }
                cx.notify();
            });

            need_fetch.sort_by(|a, b| b.number.cmp(&a.number));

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
                        for u in updated {
                            if let Some(pos) = app.prs.iter().position(|p| p.same(&u)) {
                                app.prs[pos] = u;
                            } else {
                                app.prs.push(u);
                            }
                        }
                        sort_prs(&mut app.prs, app.sort);
                        app.filter.sync_repo_list(&app.prs);
                        app.apply_filter(true);
                        app.loading = false;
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
                    save_cached_prs(&app.prs);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn handle_detail_key_down(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let key_char = event.keystroke.key_char.as_deref();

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
                "left" | "h" => {
                    if !g.images.is_empty() {
                        g.index = (g.index + g.images.len() - 1) % g.images.len();
                    }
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
                    if s.query.is_empty() {
                        v.search = None;
                    }
                }
                "backspace" => {
                    if mods.platform {
                        s.query.clear();
                    } else {
                        s.query.pop();
                    }
                }
                "u" if mods.control => s.query.clear(),
                _ => {
                    if !mods.control
                        && !mods.platform
                        && let Some(ch) = key_char
                        && !ch.chars().any(|c| c.is_control())
                    {
                        s.query.push_str(ch);
                    }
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
                    v.search = Some(DetailSearch {
                        typing: true,
                        query: String::new(),
                        match_index: 0,
                    });
                    cx.notify();
                }
            }
            Some("R") => self.reload_detail(cx),
            Some("o") => {
                if let Some(pr) = self.current_pr() {
                    self.open_in_browser(&pr);
                    self.action_status = Some(format!("Opened PR #{} in browser", pr.number));
                    cx.notify();
                }
            }
            Some("c") => self.copy_current_pr_link(cx),
            Some("?") => {
                self.help_mode = true;
                cx.notify();
            }
            _ => {}
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let key_char = event.keystroke.key_char.as_deref();

        if (mods.control && key == "c") || (mods.platform && key == "q") {
            cx.quit();
            return;
        }

        if self.help_mode {
            if key == "escape" || key == "q" || key_char == Some("?") {
                self.help_mode = false;
                cx.notify();
            }
            return;
        }

        if self.detail.is_some() {
            self.handle_detail_key_down(event, cx);
            return;
        }

        // List filter input mode
        if self.filter_mode {
            match key {
                "escape" => {
                    self.filter_mode = false;
                    self.filter.filter_text.clear();
                    self.apply_filter(false);
                    cx.notify();
                }
                "enter" => {
                    self.filter_mode = false;
                    cx.notify();
                }
                "backspace" => {
                    if mods.platform {
                        self.filter.filter_text.clear();
                    } else {
                        self.filter.filter_text.pop();
                    }
                    self.apply_filter(false);
                    cx.notify();
                }
                "u" if mods.control => {
                    self.filter.filter_text.clear();
                    self.apply_filter(false);
                    cx.notify();
                }
                _ => {
                    if !mods.control
                        && !mods.platform
                        && let Some(ch) = key_char
                        && !ch.chars().any(|c| c.is_control())
                    {
                        self.filter.filter_text.push_str(ch);
                        self.apply_filter(false);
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
                self.preview_on = false;
                cx.notify();
            } else if self.filter.is_active() {
                self.clear_all_filters(cx);
            } else {
                cx.quit();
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
                self.preview_on = !self.preview_on;
                if self.preview_on {
                    self.ensure_preview_loaded(cx);
                }
                cx.notify();
                return;
            }
            _ => {}
        }

        if mods.control || mods.platform {
            return;
        }

        match key_char {
            Some("q") => cx.quit(),
            Some("j") => self.move_cursor(1, cx),
            Some("k") => self.move_cursor(-1, cx),
            Some("g") => self.select_row(0, cx),
            Some("G") => {
                if !self.filtered.is_empty() {
                    self.select_row(self.filtered.len() - 1, cx);
                }
            }
            Some("/") if !self.preview_on => {
                self.filter_mode = true;
                self.filter.filter_text.clear();
                cx.notify();
            }
            Some("?") => {
                self.help_mode = true;
                cx.notify();
            }
            Some("a") => self.toggle_my_prs(cx),
            Some("r") => self.toggle_my_reviews(cx),
            Some("R") => self.start_refresh(cx),
            Some("v") => self.open_selected_pr(false, cx),
            Some("d") => self.open_selected_pr(true, cx),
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
            Some("c") => self.copy_current_pr_link(cx),
            _ => {}
        }
    }
}

impl Focusable for SupApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SupApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus_handle.is_focused(window) {
            window.focus(&self.focus_handle, cx);
        }

        let main_view = if self.detail.is_some() {
            pr_view::render_pr_view(self, window, cx)
        } else if self.preview_on {
            pr_view::render_split_preview(self, window, cx)
        } else {
            list_view::render_list_screen(self, window, cx)
        };

        let mut root = div()
            .id("sup-root")
            .size_full()
            .relative()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(main_view);

        if self.help_mode {
            root = root.child(list_view::render_help_overlay(cx));
        }

        root
    }
}
