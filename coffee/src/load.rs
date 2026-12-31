//! Fetching: the PR list, details, patches, images, labels, and the background warm-up.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use chrono::{DateTime, Utc};
use coffee::{Cx, pt};

use crate::app::{Detail, PrTab, SupApp};
use crate::cache::*;
use crate::diff::DiffState;
use crate::diffparse::{DiffFile, parse_unified_diff};
use crate::github::{self, MetaCache, PrStub};
use crate::highlight::highlight_files;
use crate::images::{self, ImageJob, ImageState, Loaded, Picture};
use crate::model::{PR, PrDetail};
use crate::sort::sort_prs;
use crate::theme::current_theme;
use crate::{demo, power};

const BATCH: usize = 25;
const MAX_IMAGE_LOADS: usize = 4;
const MAX_IMAGE_BYTES: usize = 48 << 20;
const HOVER_DELAY: Duration = Duration::from_millis(150);
/// Diffs longer than this show plain first and are coloured after.
const HIGHLIGHT_LINES: usize = 20_000;

pub fn repo_slug(pr: &PR) -> String {
    format!("{}/{}", pr.repository.owner.login, pr.repository.name)
}

struct Parsed {
    files: Vec<DiffFile>,
    hash: u64,
    highlighted: bool,
    dark: bool,
}

fn parse(patch: &str, hash: u64) -> Parsed {
    let dark = current_theme().is_dark;
    let mut files = parse_unified_diff(patch);
    let highlighted = files.iter().map(|f| f.line_count()).sum::<usize>() <= HIGHLIGHT_LINES;
    if highlighted {
        highlight_files(&mut files);
    }
    Parsed {
        files,
        hash,
        highlighted,
        dark,
    }
}

impl SupApp {
    pub fn spawn<R: Send + 'static>(
        &self,
        cx: &mut Cx,
        work: impl FnOnce() -> R + Send + 'static,
        done: impl FnOnce(&mut Self, R, &mut Cx) + 'static,
    ) {
        let me = cx.entity::<Self>();
        cx.spawn(&me, work, done);
    }

    pub fn after(&self, cx: &mut Cx, ms: u64, f: impl FnOnce(&mut Self, &mut Cx) + 'static) {
        let me = cx.entity::<Self>();
        cx.after(Duration::from_millis(ms), &me, f).detach();
    }

    // ---- The list ----

    pub fn start_refresh(&mut self, cx: &mut Cx) {
        if self.demo {
            self.prs = demo::demo_prs();
            sort_prs(&mut self.prs, self.sort);
            self.filter.sync_repo_list(&self.prs);
            self.refilter(true, cx);
            self.status = Some("Demo PR list refreshed".into());
            return;
        }
        self.refresh_id += 1;
        let rid = self.refresh_id;
        self.refreshing = true;
        self.error = None;
        let work = || {
            github::load_gh_token()?;
            github::fetch_viewer()
        };
        self.spawn(cx, work, move |this, res, cx| {
            if this.refresh_id != rid {
                return;
            }
            match res {
                Ok((login, fetched)) => {
                    let pinned = std::env::var("SUP_ORG").is_ok_and(|s| !s.is_empty());
                    if !pinned && !this.mine && !fetched.is_empty() {
                        this.orgs = fetched;
                    }
                    if !login.is_empty() {
                        this.user = login;
                    }
                    let meta = MetaCache {
                        orgs: this.orgs.clone(),
                        current_user: this.user.clone(),
                    };
                    std::thread::spawn(move || save_cached_meta(&meta));
                    this.discover(rid, cx);
                }
                Err(e) => this.refresh_failed(e.to_string()),
            }
        });
    }

    fn refresh_failed(&mut self, e: String) {
        self.refreshing = false;
        self.loading = false;
        if self.prs.is_empty() {
            self.error = Some(e);
        } else {
            self.status = Some(format!("Error: {e}"));
        }
    }

    fn discover(&mut self, rid: u64, cx: &mut Cx) {
        let shards = github::search_shards(&self.orgs, self.mine);
        if shards.is_empty() {
            self.refreshing = false;
            self.loading = false;
            return;
        }
        let work = move || {
            let (mut stubs, mut err) = (Vec::<PrStub>::new(), None);
            std::thread::scope(|s| {
                let jobs: Vec<_> = shards
                    .iter()
                    .map(|q| s.spawn(move || github::discover_shard(q)))
                    .collect();
                for j in jobs {
                    match j.join().unwrap() {
                        Ok(found) => stubs.extend(found),
                        Err(e) => err = err.take().or(Some(e.to_string())),
                    }
                }
            });
            (stubs, err)
        };
        self.spawn(cx, work, move |this, (stubs, err), cx| {
            if this.refresh_id != rid {
                return;
            }
            let failed = err.is_some();
            if let Some(e) = err {
                match this.prs.is_empty() {
                    true => this.error = Some(e),
                    false => this.status = Some(format!("Error: {e}")),
                }
            }
            let mut at: HashMap<String, usize> = this
                .prs
                .iter()
                .enumerate()
                .map(|(i, p)| (p.key(), i))
                .collect();
            let mut found = HashSet::new();
            let mut stale = Vec::new();
            for s in stubs {
                let stub = s.as_pr();
                let key = stub.key();
                found.insert(key.clone());
                if let Some(&i) = at.get(&key) {
                    let cur = &mut this.prs[i];
                    if cur.partial
                        || cur.updated_at != s.updated_at
                        || cur.head_ref_oid != s.head_ref_oid
                    {
                        cur.title = s.title;
                        cur.head_ref_name = s.head_ref_name;
                        cur.is_draft = s.is_draft;
                        stale.push(stub);
                    }
                } else {
                    at.insert(key, this.prs.len());
                    this.prs.push(stub.clone());
                    stale.push(stub);
                }
            }
            if !failed {
                this.prs.retain(|p| found.contains(&p.key()));
            }
            this.prs_changed(cx);
            stale.sort_by_key(|pr| std::cmp::Reverse(pr.number));
            this.fetch_batches(rid, stale, failed, cx);
        });
    }

    fn prs_changed(&mut self, cx: &mut Cx) {
        sort_prs(&mut self.prs, self.sort);
        self.filter.sync_repo_list(&self.prs);
        self.refilter(true, cx);
        if !self.prs.is_empty() {
            self.loading = false;
        }
    }

    fn fetch_batches(&mut self, rid: u64, mut left: Vec<PR>, failed: bool, cx: &mut Cx) {
        if left.is_empty() {
            self.refreshing = false;
            self.loading = false;
            if !failed {
                self.last_refresh = Some(Instant::now());
                self.save_prs_soon(cx);
                self.enqueue_warm(cx);
            }
            return self.schedule_refresh(cx);
        }
        let batch: Vec<PR> = left.drain(..left.len().min(BATCH)).collect();
        self.spawn(
            cx,
            move || github::fetch_pr_batch(&batch),
            move |this, res, cx| {
                if this.refresh_id != rid {
                    return;
                }
                if let Ok(updated) = res {
                    let mut at: HashMap<String, usize> = this
                        .prs
                        .iter()
                        .enumerate()
                        .map(|(i, p)| (p.key(), i))
                        .collect();
                    for u in updated {
                        match at.get(&u.key()) {
                            Some(&i) => this.prs[i] = u,
                            None => {
                                at.insert(u.key(), this.prs.len());
                                this.prs.push(u);
                            }
                        }
                    }
                    this.prs_changed(cx);
                    this.save_prs_soon(cx);
                }
                this.fetch_batches(rid, left, failed, cx);
            },
        );
    }

    pub fn schedule_refresh(&mut self, cx: &mut Cx) {
        self.refresh_timer = None;
        if self.demo || !self.active {
            return;
        }
        let me = cx.entity::<Self>();
        let wait = power::auto_refresh_interval(power::current_power_profile());
        self.refresh_timer = Some(cx.after(wait, &me, |this: &mut Self, cx| {
            if !this.refreshing {
                this.start_refresh(cx);
            }
        }));
    }

    pub fn save_prs_soon(&mut self, cx: &mut Cx) {
        if self.demo || std::mem::replace(&mut self.prs_save_scheduled, true) {
            return;
        }
        self.after(cx, 500, |this, _| {
            this.prs_save_scheduled = false;
            let prs = this.prs.clone();
            std::thread::spawn(move || save_cached_prs(&prs));
        });
    }

    // ---- One PR ----

    pub fn open_detail(&mut self, pr: PR, tab: PrTab, cx: &mut Cx) {
        let key = pr.key();
        self.fetch_labels(&pr, cx);
        if self.demo {
            self.load_demo(&key);
        }
        let mut diff = DiffState::new(None, true);
        match std::env::var("SUP_DIFF_LAYOUT").as_deref() {
            Ok("split") => diff.split = Some(true),
            Ok("unified") => diff.split = Some(false),
            _ => {}
        }
        self.detail = Some(Detail {
            pr: pr.clone(),
            detail: None,
            loading: true,
            err: None,
            tab,
            diff,
            gallery: None,
            search: None,
        });
        self.detail_open = true;
        self.status = None;
        cx.blur();
        for k in ["conv", "diff", "rows", "tree"] {
            cx.scroll_to(k, pt(0.0, 0.0), false);
        }
        let known = self.details.contains(&key) && self.pr_cache.contains_key(&key);
        if self.demo || known {
            return self.fill_detail(pr, cx);
        }
        let disk_key = key.clone();
        self.spawn(
            cx,
            move || read_pr_disk_cache(&disk_key),
            move |this, disk, cx| {
                // A fetch may have landed first, and it is newer.
                if !this.details.contains(&key) {
                    this.take_disk_detail(&key, disk);
                }
                if this.detail.as_ref().is_some_and(|v| v.pr.key() == key) {
                    this.fill_detail(pr, cx);
                }
            },
        );
    }

    /// Shows what is cached of the PR that was just opened, and fetches what isn't.
    fn fill_detail(&mut self, pr: PR, cx: &mut Cx) {
        let key = pr.key();
        self.details.touch(&key);
        self.patches.touch(&key);
        let detail = self.details.get(&key).cloned();
        let files = self.patches.get(&key).cloned();
        let (mut loading, mut diff_loading) = (false, false);
        if !self.demo {
            let entry = self.pr_cache.entry(key.clone()).or_default();
            // Threads cached before ids were fetched can't be answered, so fetch those again.
            let no_ids = detail
                .as_ref()
                .is_some_and(|d| d.review_threads.nodes.iter().any(|t| t.id.is_empty()));
            if no_ids && entry.detail_fetched_instant.is_none() {
                entry.detail_at = None;
            }
            loading = entry.detail_pending || detail.is_none() || !entry.detail_fresh(&pr);
            diff_loading = entry.patch_pending || !entry.patch_fresh(&pr) || files.is_none();
        }
        if let Some(d) = &detail {
            self.queue_images(&d.clone(), false, cx);
        }
        if let Some(v) = self.detail.as_mut() {
            (v.detail, v.loading, v.diff.loading) = (detail, loading, diff_loading);
            if let Some(files) = files {
                v.diff.set_files(files);
            }
        }
        if !self.demo {
            self.ensure_patch_parsed(&key, cx);
            self.fetch_missing(pr, true, cx);
        }
        self.files_shown(cx);
    }

    fn load_demo(&mut self, key: &str) {
        let Some(entry) = demo::demo_entry_map().get(key).copied() else {
            return;
        };
        if !self.details.contains(key) {
            self.details
                .insert(key.into(), Arc::new(entry.detail.clone()));
        }
        if !self.patches.contains(key) {
            self.patches
                .insert(key.into(), Arc::new(parse(&entry.patch, 0).files));
        }
    }

    pub fn load_demo_detail(&mut self, key: &str) {
        if let Some(entry) = demo::demo_entry_map().get(key)
            && !self.details.contains(key)
        {
            self.details
                .insert(key.into(), Arc::new(entry.detail.clone()));
        }
    }

    /// The warm-up wrote a newer copy of the PR on screen to disk.
    fn reread_detail(&mut self, key: String, cx: &mut Cx) {
        let disk_key = key.clone();
        self.spawn(
            cx,
            move || read_pr_disk_cache(&disk_key),
            move |this, disk, cx| {
                if !this.details.contains(&key) {
                    this.take_disk_detail(&key, disk);
                }
                let detail = this.details.get(&key).cloned();
                if let Some(v) = this.detail.as_mut().filter(|v| v.pr.key() == key) {
                    v.detail = detail.or(v.detail.take());
                    v.loading = false;
                    this.ensure_patch_parsed(&key, cx);
                }
            },
        );
    }

    fn take_disk_detail(&mut self, key: &str, disk: Option<LoadedDiskCache>) {
        let Some(disk) = disk else { return };
        let entry = self.pr_cache.entry(key.to_string()).or_default();
        if disk.has_patch && !entry.has_patch {
            entry.head = disk.head;
            entry.has_patch = true;
        }
        if let Some(d) = disk.detail {
            entry.has_detail = true;
            entry.detail_updated_at = d.updated_at;
            entry.detail_fp = disk.fp;
            entry.detail_at = disk.detail_at;
            self.details.insert(key.into(), d);
        }
    }

    /// Images and sizes the Files tab needs, once it is on show.
    pub fn files_shown(&mut self, cx: &mut Cx) {
        let Some(v) = self.open().filter(|v| v.tab == PrTab::Files) else {
            return;
        };
        let (pr, files, detail) = (v.pr.clone(), v.diff.files.clone(), v.detail.clone());
        let (base, head) = images::resolve_diff_refs(&pr, detail.as_deref());
        let jobs = images::collect_diff_image_jobs(&pr, &base, &head, &files, self.demo);
        self.queue_jobs(jobs, false, cx);

        let key = pr.key();
        let specs: Vec<_> = files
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
        let known = self.binary_sizes.contains_key(&key) || head.is_empty();
        if self.demo || known || specs.is_empty() || !self.binary_sizes_pending.insert(key.clone())
        {
            return;
        }
        let work = move || github::fetch_binary_file_sizes(&pr, &base, &head, &specs);
        self.spawn(cx, work, move |this, res, _| {
            this.binary_sizes_pending.remove(&key);
            if let Ok(sizes) = res {
                this.binary_sizes.insert(key, sizes);
            }
        });
    }

    pub fn reload_detail(&mut self, cx: &mut Cx) {
        let demo = self.demo;
        let Some(v) = self.open_mut() else { return };
        let pr = v.pr.clone();
        if demo {
            self.status = Some("Reloaded demo PR".into());
            return;
        }
        (v.loading, v.err, v.diff.loading, v.diff.err) = (true, None, true, None);
        self.binary_sizes.remove(&pr.key());
        self.fetch_detail(pr.clone(), true, cx);
        self.fetch_patch(pr, cx);
    }

    pub fn fetch_missing(&mut self, pr: PR, images: bool, cx: &mut Cx) {
        let entry = self.pr_cache.entry(pr.key()).or_default();
        let detail = !entry.detail_pending && !entry.detail_fresh(&pr);
        let patch = !entry.patch_pending && !entry.patch_fresh(&pr);
        entry.detail_pending |= detail;
        entry.patch_pending |= patch;
        if detail {
            self.fetch_detail(pr.clone(), images, cx);
        }
        if patch {
            self.fetch_patch(pr, cx);
        }
    }

    pub fn fetch_detail(&mut self, pr: PR, images: bool, cx: &mut Cx) {
        if self.demo {
            return;
        }
        let key = pr.key();
        let old = self.pr_cache.get(&key).map_or(0, |e| e.detail_fp);
        let disk_key = key.clone();
        let work = move || -> Result<(Arc<PrDetail>, u64, DateTime<Utc>)> {
            let (detail, raw) = github::fetch_pr_detail(&pr)?;
            let (fp, now) = (detail_fingerprint(&raw), Utc::now());
            if fp != old {
                update_pr_disk_cache(&disk_key, Some(&raw), Some(now), None, None);
            }
            Ok((Arc::new(detail), fp, now))
        };
        self.spawn(cx, work, move |this, res, cx| {
            let entry = this.pr_cache.entry(key.clone()).or_default();
            entry.detail_pending = false;
            match res {
                Ok((detail, fp, now)) => {
                    let changed = fp != entry.detail_fp;
                    entry.has_detail = true;
                    entry.detail_updated_at = detail.updated_at;
                    entry.detail_fp = fp;
                    entry.detail_at = Some(now);
                    entry.detail_fetched_instant = Some(Instant::now());
                    this.details.insert(key.clone(), detail.clone());
                    if images {
                        this.queue_images(&detail, true, cx);
                    }
                    if let Some(v) = this.detail.as_mut().filter(|v| v.pr.key() == key) {
                        (v.loading, v.err) = (false, None);
                        if changed || v.detail.is_none() {
                            v.detail = Some(detail);
                            // Its commits are in the image URLs.
                            this.files_shown(cx);
                        }
                    }
                }
                Err(e) => {
                    if let Some(v) = this.detail.as_mut().filter(|v| v.pr.key() == key) {
                        (v.loading, v.err) = (false, Some(e.to_string()));
                    }
                }
            }
        });
    }

    fn fetch_patch(&mut self, pr: PR, cx: &mut Cx) {
        let (key, head) = (pr.key(), pr.head_ref_oid.clone());
        let (disk_key, disk_head) = (key.clone(), head.clone());
        let work = move || -> Result<Parsed> {
            let patch = github::fetch_pr_patch(&pr)?;
            let head = (!disk_head.is_empty()).then_some(disk_head.as_str());
            update_pr_disk_cache(&disk_key, None, None, Some(&patch), head);
            Ok(parse(&patch, str_hash(&patch)))
        };
        self.spawn(cx, work, move |this, res, cx| {
            let known_head = this
                .details
                .get(&key)
                .map(|d| d.head_ref_oid.clone())
                .unwrap_or_default();
            let entry = this.pr_cache.entry(key.clone()).or_default();
            entry.patch_pending = false;
            match res {
                Ok(parsed) => {
                    entry.has_patch = true;
                    entry.head = if head.is_empty() { known_head } else { head };
                    this.show_patch(key, parsed, false, cx);
                }
                Err(e) => {
                    if let Some(v) = this.detail.as_mut().filter(|v| v.pr.key() == key) {
                        (v.diff.loading, v.diff.err) = (false, Some(e.to_string()));
                    }
                }
            }
        });
    }

    /// Reads the cached patch from disk, off the main thread.
    pub fn ensure_patch_parsed(&mut self, key: &str, cx: &mut Cx) {
        if self.patches.contains(key) {
            return;
        }
        let Some(entry) = self
            .pr_cache
            .get_mut(key)
            .filter(|e| e.has_patch && !e.parsing)
        else {
            return;
        };
        entry.parsing = true;
        let key = key.to_string();
        let disk_key = key.clone();
        let work =
            move || read_pr_disk_patch(&disk_key).map(|(patch, _, hash)| parse(&patch, hash));
        self.spawn(cx, work, move |this, parsed, cx| {
            let entry = this.pr_cache.entry(key.clone()).or_default();
            entry.parsing = false;
            match parsed {
                Some(p) if entry.patch_hash == 0 || entry.patch_hash == p.hash => {
                    let pending = entry.patch_pending;
                    this.show_patch(key, p, pending, cx);
                }
                // A newer one landed while this was being read.
                Some(_) => {}
                None => entry.has_patch = false,
            }
        });
    }

    fn show_patch(&mut self, key: String, p: Parsed, pending: bool, cx: &mut Cx) {
        let entry = self.pr_cache.entry(key.clone()).or_default();
        entry.patch_hash = p.hash;
        let coloured = p.highlighted && p.dark == current_theme().is_dark;
        let files = Arc::new(p.files);
        if coloured {
            self.patches.insert(key.clone(), files.clone());
        }
        if let Some(v) = self.detail.as_mut().filter(|v| v.pr.key() == key) {
            v.diff.set_files(files.clone());
            (v.diff.loading, v.diff.err) = (pending, None);
        }
        self.files_shown(cx);
        if coloured {
            return;
        }
        let work = move || {
            let mut files = (*files).clone();
            highlight_files(&mut files);
            Arc::new(files)
        };
        self.spawn(cx, work, move |this, files, _| {
            if this
                .pr_cache
                .get(&key)
                .is_none_or(|e| e.patch_hash != p.hash)
            {
                return;
            }
            this.patches.insert(key.clone(), files.clone());
            if let Some(v) = this.detail.as_mut().filter(|v| v.pr.key() == key) {
                v.diff.set_files(files);
            }
        });
    }

    /// Colours the open diff again after a switch between light and dark.
    pub fn recolor(&mut self, cx: &mut Cx) {
        crate::widgets::match_appearance();
        self.patches.clear();
        let Some(v) = self.detail.as_ref() else {
            return;
        };
        let (key, files) = (v.pr.key(), v.diff.files.clone());
        let hash = self.pr_cache.get(&key).map_or(0, |e| e.patch_hash);
        let work = move || {
            let mut files = (*files).clone();
            highlight_files(&mut files);
            Arc::new(files)
        };
        self.spawn(cx, work, move |this, files, _| {
            if this.pr_cache.get(&key).map_or(0, |e| e.patch_hash) != hash {
                return;
            }
            this.patches.insert(key.clone(), files.clone());
            if let Some(v) = this.detail.as_mut().filter(|v| v.pr.key() == key) {
                v.diff.set_files(files);
            }
        });
    }

    pub fn ensure_preview_loaded(&mut self, cx: &mut Cx) {
        let Some(pr) = self.filtered.get(self.cursor).cloned() else {
            return;
        };
        let key = pr.key();
        if self.demo {
            self.load_demo_detail(&key);
        }
        if let Some(d) = self.details.get(&key).cloned() {
            self.details.touch(&key);
            return self.queue_images(&d, false, cx);
        }
        if self.demo {
            return;
        }
        let disk_key = key.clone();
        self.spawn(
            cx,
            move || read_pr_disk_cache(&disk_key),
            move |this, disk, cx| {
                this.take_disk_detail(&key, disk);
                if let Some(d) = this.details.get(&key).cloned() {
                    this.queue_images(&d, false, cx);
                }
                let entry = this.pr_cache.entry(key).or_default();
                if !entry.detail_pending && !entry.detail_fresh(&pr) {
                    entry.detail_pending = true;
                    this.fetch_detail(pr, true, cx);
                }
            },
        );
    }

    /// Fetches the PR the cursor rests on, so opening it is instant.
    pub fn schedule_hover_prefetch(&mut self, cx: &mut Cx) {
        if self.demo || self.detail_open {
            return;
        }
        self.hover_seq += 1;
        let seq = self.hover_seq;
        self.after(cx, HOVER_DELAY.as_millis() as u64, move |this, cx| {
            let still = this.hover_seq == seq && !this.detail_open;
            let Some(pr) = this.filtered.get(this.cursor).cloned().filter(|_| still) else {
                return;
            };
            let key = pr.key();
            if this.details.contains(&key) {
                return this.fetch_missing(pr, this.preview, cx);
            }
            let disk_key = key.clone();
            this.spawn(
                cx,
                move || read_pr_disk_cache(&disk_key),
                move |this, disk, cx| {
                    if this.hover_seq == seq {
                        this.take_disk_detail(&key, disk);
                        this.fetch_missing(pr, this.preview, cx);
                    }
                },
            );
        });
    }

    // ---- Warm-up ----

    pub fn enqueue_warm(&mut self, cx: &mut Cx) {
        let (concurrency, max) = power::warm_budget(power::current_power_profile());
        self.warm_queue.clear();
        (self.warm_done, self.warm_total) = (0, 0);
        if self.demo || !self.active || concurrency == 0 {
            return;
        }
        self.warm_queue = build_warm_queue(&self.prs, &self.filtered, self.cursor, max);
        self.warm_total = self.warm_queue.len();
        self.pump_warm(cx);
    }

    fn pump_warm(&mut self, cx: &mut Cx) {
        let (concurrency, _) = power::warm_budget(power::current_power_profile());
        while self.active && self.warm_in_flight < concurrency {
            let Some(pr) = self.warm_queue.pop_front() else {
                break;
            };
            let key = pr.key();
            let entry = self.pr_cache.entry(key.clone()).or_default();
            if entry.detail_pending || entry.patch_pending {
                self.warm_done += 1;
                continue;
            }
            entry.detail_pending = true;
            entry.patch_pending = true;
            self.warm_in_flight += 1;
            let disk_key = key.clone();
            let work = move || {
                let meta = read_pr_disk_meta(&disk_key);
                let old_detail = meta
                    .as_ref()
                    .filter(|m| m.has_detail)
                    .and_then(|m| m.detail_updated_at);
                let old_head = meta
                    .as_ref()
                    .filter(|m| m.has_patch)
                    .map(|m| m.head.clone())
                    .unwrap_or_default();
                let want_detail = old_detail.is_none() || old_detail != pr.updated_at;
                let want_patch = old_head.is_empty() || old_head != pr.head_ref_oid;
                let (detail, patch) = std::thread::scope(|s| {
                    let d = want_detail.then(|| s.spawn(|| github::fetch_pr_detail(&pr)));
                    let p = want_patch.then(|| s.spawn(|| github::fetch_pr_patch(&pr)));
                    (
                        d.and_then(|d| d.join().unwrap().ok()),
                        p.and_then(|p| p.join().unwrap().ok()),
                    )
                });
                // Straight to disk; only the fingerprints come back, so memory stays flat.
                if detail.is_some() || patch.is_some() {
                    let raw = detail.as_ref().map(|(_, raw)| raw.as_slice());
                    let head = patch
                        .is_some()
                        .then_some(pr.head_ref_oid.as_str())
                        .filter(|h| !h.is_empty());
                    update_pr_disk_cache(
                        &disk_key,
                        raw,
                        raw.map(|_| Utc::now()),
                        patch.as_deref(),
                        head,
                    );
                }
                read_pr_disk_meta(&disk_key)
            };
            self.spawn(cx, work, move |this, meta, cx| {
                this.warm_in_flight -= 1;
                this.warm_done += 1;
                let entry = this.pr_cache.entry(key.clone()).or_default();
                entry.detail_pending = false;
                entry.patch_pending = false;
                if let Some(m) = meta {
                    let new_detail = m.detail_fp != entry.detail_fp;
                    let new_patch = m.head != entry.head;
                    entry.has_detail = m.has_detail;
                    entry.detail_updated_at = m.detail_updated_at;
                    entry.detail_fp = m.detail_fp;
                    entry.detail_at = m.detail_at;
                    entry.has_patch = m.has_patch;
                    entry.head = m.head;
                    if new_patch {
                        entry.patch_hash = 0;
                        this.patches.remove(&key);
                    }
                    if new_detail {
                        this.details.remove(&key);
                    }
                    if this.detail_open && this.detail.as_ref().is_some_and(|v| v.pr.key() == key) {
                        this.reread_detail(key, cx);
                    }
                }
                this.pump_warm(cx);
                if this.warm_in_flight == 0 {
                    release_unused_memory();
                }
            });
        }
    }

    // ---- Images ----

    pub fn queue_images(&mut self, d: &PrDetail, retry: bool, cx: &mut Cx) {
        self.queue_jobs(images::detail_images(d, current_theme().is_dark), retry, cx);
    }

    fn queue_jobs(&mut self, jobs: Vec<ImageJob>, retry: bool, cx: &mut Cx) {
        for job in jobs {
            match self.images.get(&job.key) {
                Some(ImageState::Failed(_)) if retry => {}
                Some(ImageState::Ready(p)) if p.reel.is_some() => {
                    self.play(job.key, cx);
                    continue;
                }
                Some(_) => continue,
                None => {}
            }
            self.images.insert(job.key.clone(), ImageState::Loading);
            self.image_queue.push_back(job);
        }
        self.pump_images(cx);
    }

    fn pump_images(&mut self, cx: &mut Cx) {
        while self.images_loading < MAX_IMAGE_LOADS {
            let Some(job) = self.image_queue.pop_front() else {
                return;
            };
            self.images_loading += 1;
            let key = job.key.clone();
            self.spawn(
                cx,
                move || images::load_picture(&job.key, &job.download_url),
                move |this, res, cx| match res {
                    Ok(Loaded::Picture(p)) => this.image_loaded(key, Ok(p), cx),
                    Ok(Loaded::Svg(svg)) => this.paint_svg(key, svg, cx),
                    Err(e) => this.image_loaded(key, Err(e), cx),
                },
            );
        }
    }

    fn image_loaded(&mut self, key: String, res: Result<Picture>, cx: &mut Cx) {
        self.images_loading -= 1;
        self.image_gen += 1;
        let state = match res {
            Ok(p) => ImageState::Ready(p),
            Err(e) => ImageState::Failed(e.to_string()),
        };
        self.images.insert(key.clone(), state);
        self.trim_images();
        self.pump_images(cx);
        self.play(key, cx);
    }

    fn paint_svg(&mut self, key: String, svg: Vec<u8>, cx: &mut Cx) {
        if self.painter.is_none() {
            self.painter = crate::webkit::Painter::new();
        }
        let me = cx.entity::<Self>();
        let bytes = svg.clone();
        let done = move |drawn| {
            coffee::on_main(move |cx| {
                me.update(cx, |this, cx| {
                    this.painting.0 -= 1;
                    let work = move || images::svg_picture(&svg, drawn);
                    this.spawn(cx, work, move |this, p, cx| this.image_loaded(key, p, cx));
                    let now = this.painting;
                    // WebKit's processes are worth 60 MB: keep them only while there is more to draw.
                    this.after(cx, 3000, move |this, _| {
                        if this.painting == now && now.0 == 0 {
                            this.painter = None;
                        }
                    });
                });
            });
        };
        self.painting = (self.painting.0 + 1, self.painting.1 + 1);
        match &self.painter {
            Some(p) => p.draw(&bytes, done),
            None => done(Err(anyhow::anyhow!("no WebKit"))),
        }
    }

    fn play(&mut self, key: String, cx: &mut Cx) {
        let Some(ImageState::Ready(p)) = self.images.get(&key) else {
            return;
        };
        if p.reel.is_none() {
            return;
        }
        let p = p.clone();
        let player = *self.player.get_or_insert_with(|| {
            let me = cx.entity::<Self>();
            cx.new(crate::player::Player::new(me))
        });
        player.update_if(cx, |player, cx| {
            player.play(key, &p, cx);
            false
        });
    }

    /// Drops the pictures of PRs that aren't open once they take too much memory.
    fn trim_images(&mut self) {
        let bytes = |s: &ImageState| {
            if let ImageState::Ready(p) = s {
                p.bytes
            } else {
                0
            }
        };
        if self.images.values().map(bytes).sum::<usize>() <= MAX_IMAGE_BYTES {
            return;
        }
        let dark = current_theme().is_dark;
        let mut keep: HashSet<String> = HashSet::new();
        if let Some(v) = &self.detail {
            let (base, head) = images::resolve_diff_refs(&v.pr, v.detail.as_deref());
            let mut jobs =
                images::collect_diff_image_jobs(&v.pr, &base, &head, &v.diff.files, self.demo);
            jobs.extend(v.detail.iter().flat_map(|d| images::detail_images(d, dark)));
            keep.extend(jobs.into_iter().map(|j| j.key));
        }
        if let Some(d) = self
            .filtered
            .get(self.cursor)
            .and_then(|p| self.details.get(&p.key()))
        {
            keep.extend(images::detail_images(d, dark).into_iter().map(|j| j.key));
        }
        self.images
            .retain(|k, s| keep.contains(k) || matches!(s, ImageState::Loading));
    }

    // ---- Labels ----

    /// Fetches the repository's labels once per run, after loading the last copy.
    pub fn fetch_labels(&mut self, pr: &PR, cx: &mut Cx) {
        let repo = repo_slug(pr);
        if self.demo || !self.labels_fetched.insert(repo.clone()) {
            return;
        }
        let (saved, of) = (repo.clone(), repo.clone());
        self.spawn(
            cx,
            move || load_cached_labels(&saved),
            move |this, labels, _| {
                if let Some(labels) = labels.filter(|_| !this.labels.contains_key(&of)) {
                    this.labels.insert(of, labels);
                }
            },
        );
        let (pr, slug) = (pr.clone(), repo.clone());
        let work = move || github::fetch_repo_labels(&pr).inspect(|l| save_cached_labels(&slug, l));
        self.spawn(cx, work, move |this, res, _| {
            this.labels_arrived(&repo, res)
        });
    }
}
