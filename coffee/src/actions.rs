//! `run` does an `Act`. Changes on GitHub show at once and are checked against its answer.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use coffee::pasteboard::{Item, general};
use coffee::*;

use crate::app::{Act, Confirm, Gallery, PrTab, SignIn, SupApp, Write};
use crate::cache::{load_cached_people, save_cached_people};
use crate::github::{self, RepoLabel, ReviewerCandidate};
use crate::images::{
    ImageState, collect_diff_image_jobs, detail_images, is_inline_badge_image, resolve_diff_refs,
};
use crate::load::repo_slug;
use crate::modals::*;
use crate::model::{
    Actor, Comment, Label, PR, PrDetail, RequestedReviewer, ReviewRequest, ReviewThread,
};
use crate::open_in::OpenIn;
use crate::sort::sort_prs;
use crate::theme::{current_material, current_theme, set_material_by_id, set_theme_by_id};
use crate::url_handler::{self, open_url_in_browser};

impl SupApp {
    pub fn say(&mut self, s: impl Into<String>) {
        self.status = Some(s.into());
    }

    pub fn browse(&self, url: &str, cx: &mut Cx) {
        if cx.is_headless() {
            cx.open_url(url);
        } else {
            open_url_in_browser(url, false);
        }
    }

    pub fn run(&mut self, act: Act, cx: &mut Cx) {
        let pr = self.current_pr();
        match act {
            Act::Url(url) => match url_handler::parse_github_link(&url) {
                Some(link @ url_handler::GithubLink::Pr { .. }) => self.open_link(link, cx),
                _ => self.browse(&url, cx),
            },
            Act::Copy(s, said) => {
                general().set(&[Item::Text(&s)]);
                self.say(said);
            }
            Act::Image(key) => self.open_gallery(&key, cx),

            Act::Select(i) => self.select(i, cx),
            Act::OpenRow(i) => {
                self.select(i, cx);
                self.run(Act::OpenPr(PrTab::Conversation), cx);
            }
            Act::OpenPr(tab) => {
                if let Some(pr) = pr {
                    self.open_detail(pr, tab, cx);
                }
            }
            Act::ClosePr => {
                self.detail_open = false;
                self.status = None;
                if let Some(v) = self.detail.as_mut() {
                    (v.gallery, v.search) = (None, None);
                }
                cx.blur();
                crate::cache::release_unused_memory();
            }
            Act::TogglePreview => {
                self.preview = !self.preview;
                if self.preview {
                    self.ensure_preview_loaded(cx);
                }
            }
            Act::ShowAll => {
                self.filter.author_filter.clear();
                self.refilter(false, cx);
            }
            Act::ToggleMyPrs => {
                self.filter.toggle_my_prs(&self.user);
                self.refilter(false, cx);
            }
            Act::ToggleMyReviews => {
                self.filter.toggle_my_reviews(&self.user);
                self.refilter(false, cx);
            }
            Act::CycleStatus(by) => {
                self.filter.cycle_status(by);
                self.refilter(false, cx);
            }
            Act::CycleRepo(by) => {
                self.filter.cycle_repo(by);
                self.refilter(false, cx);
            }
            Act::JumpRepo(i) => {
                self.filter.repo_filter_index = i;
                self.refilter(false, cx);
            }
            Act::ClearFilters => {
                if self.filter.is_active() {
                    self.filter.clear_all();
                    self.refilter(false, cx);
                }
            }
            Act::SortBy(col) => {
                self.sort.pick(col);
                sort_prs(&mut self.prs, self.sort);
                self.refilter(false, cx);
            }
            Act::Search if self.detail_open => self.start_find(cx),
            Act::Search => cx.focus("search"),
            Act::Refresh if self.detail_open => self.reload_detail(cx),
            Act::Refresh => self.start_refresh(cx),

            Act::Tab(tab) => {
                if let Some(v) = self.open_mut() {
                    v.tab = tab;
                    v.search = None;
                    cx.blur();
                    self.files_shown(cx);
                }
            }
            Act::Reload => self.reload_detail(cx),
            Act::Gallery => self.open_gallery("", cx),
            Act::GalleryStep(by) => {
                if let Some(g) = self.open_mut().and_then(|v| v.gallery.as_mut()) {
                    g.index = (g.index as isize + by).rem_euclid(g.images.len() as isize) as usize;
                }
            }
            Act::CloseGallery => {
                if let Some(v) = self.open_mut() {
                    v.gallery = None;
                }
            }
            Act::CycleLayout => {
                if let Some(v) = self.open_mut() {
                    v.diff.split = match v.diff.split {
                        None => Some(true),
                        Some(true) => Some(false),
                        Some(false) => None,
                    };
                }
            }
            Act::SetSplit(on) => {
                if let Some(v) = self.open_mut() {
                    v.diff.split = Some(on);
                }
            }
            Act::ToggleWrap => {
                if let Some(v) = self.open_mut() {
                    v.diff.wrap = !v.diff.wrap;
                }
            }
            Act::ToggleFile(i) => {
                if let Some(v) = self.open_mut()
                    && let Some(f) = v.diff.files.get(i)
                {
                    let (path, now) = (f.path().to_string(), !v.diff.is_collapsed(f));
                    v.diff.collapsed.insert(path, now);
                }
            }
            Act::JumpFile(i) => {
                if let Some(d) = self.open().map(|v| &v.diff)
                    && let Some(&m) = d.file_marks.get(i)
                {
                    cx.scroll_to("diff", pt(0.0, d.tops[m]), false);
                }
            }
            Act::StepFile(by) => self.step_mark(by, false, cx),
            Act::StepThread(by) => self.step_mark(by, true, cx),
            Act::ToggleThread(key) => {
                if let Some((pr, t)) = self.shown_thread(&key) {
                    let ui = self.thread_ui(&pr, &key);
                    ui.collapsed = Some(!ui.collapsed.unwrap_or(t.is_resolved));
                    self.thread_gen += 1;
                    cx.blur();
                }
            }
            Act::Flip(id) => {
                if !self.flipped.remove(&id) {
                    self.flipped.insert(id);
                }
                self.image_gen += 1;
            }
            Act::SendReply(key) => self.send_reply(key, cx),
            Act::Resolve(key, on) => self.resolve(key, on, cx),

            Act::Merge => self.open_merge(None, cx),
            Act::MergeWith(id) => self.open_merge(Some(id), cx),
            Act::MergeMenu => self.merge_menu(cx),
            Act::Ask(what) => {
                if let Some(pr) = pr {
                    self.show(Modal::Confirm(what, pr), cx);
                }
            }
            Act::ToggleDraft => {
                if let Some(pr) = pr {
                    let what = if pr.is_draft {
                        Confirm::Ready
                    } else {
                        Confirm::Draft
                    };
                    self.show(Modal::Confirm(what, pr), cx);
                }
            }
            Act::Write(kind) => self.open_comment(kind, cx),
            Act::EditReviewers => self.open_reviewers(cx),
            Act::EditLabels => self.open_labels(cx),
            Act::ApproveRuns => self.approve_runs(cx),
            Act::Checkout => self.checkout(cx),
            Act::OpenIn(to) => self.open_in(to, cx),
            Act::OpenInMenu => self.open_in_menu(cx),
            Act::Browser => {
                if let Some(pr) = pr {
                    self.browse(&pr.url(), cx);
                    self.say(format!("Opened PR #{} in browser", pr.number));
                }
            }
            Act::BrowserAll => {
                for pr in &self.filtered {
                    self.browse(&pr.url(), cx);
                }
                self.say(format!("Opened {} PRs in browser", self.filtered.len()));
            }
            Act::CopyLink => {
                if let Some(pr) = pr {
                    general().set(&[Item::Text(&pr.url())]);
                    self.say(format!("Copied link to PR #{}", pr.number));
                }
            }

            Act::Palette => {
                let all = crate::modals::commands(self, "");
                self.show(Modal::Palette(Picker::default(), all), cx);
            }
            Act::Help => self.show(Modal::Help(String::new()), cx),
            Act::Themes => {
                let id = current_theme().id;
                let at = crate::theme::THEMES
                    .iter()
                    .position(|s| s.id == id)
                    .unwrap_or(0);
                self.show(
                    Modal::Theme(
                        Picker {
                            query: String::new(),
                            cursor: at,
                        },
                        id,
                    ),
                    cx,
                );
                cx.scroll_to(
                    "pick",
                    pt(0.0, (at as f32 * PICK_H - 150.0).max(0.0)),
                    false,
                );
            }
            Act::Fonts(target) => {
                let options = target.options();
                let before = target.name();
                let at = options.iter().position(|o| o == before).unwrap_or(0);
                let p = Picker {
                    query: String::new(),
                    cursor: at,
                };
                self.show(
                    Modal::Font {
                        p,
                        target,
                        options,
                        before,
                    },
                    cx,
                );
                cx.scroll_to(
                    "pick",
                    pt(0.0, (at as f32 * PICK_H - 150.0).max(0.0)),
                    false,
                );
            }
            Act::Feedback => {
                let f = self.feedback_draft.take().unwrap_or_default();
                self.show(Modal::Feedback(f), cx);
            }
            Act::Extension => self.show(Modal::Extension(ExtensionState::open()), cx),
            Act::CloseModal => self.close_modal(cx),
            Act::Submit => self.submit(cx),
            Act::Pick(i) => self.pick(i, cx),
            Act::ToggleBranchDelete => self.merge_state(|m| m.delete_branch = !m.delete_branch),
            Act::ToggleAuto => {
                self.merge_state(|m| (m.auto, m.admin) = (!m.auto, m.admin && m.auto))
            }
            Act::ToggleAdmin => {
                let ok = self
                    .modal_detail()
                    .is_some_and(|d| d.viewer_can_merge_as_admin);
                if ok {
                    self.merge_state(|m| (m.admin, m.auto) = (!m.admin, m.auto && m.admin));
                }
            }
            Act::Mention(id) => self.accept_mention(&id, cx),
            Act::Category(i) => {
                if let Some(Modal::Feedback(f)) = &mut self.modal {
                    f.category = i;
                }
            }
            Act::SetTheme(id) => self.set_theme(id, cx),
            Act::SetMaterial(id) => {
                let was = current_material().is_glass();
                set_material_by_id(id);
                if current_material().is_glass() != was {
                    crate::reopen_window(cx.entity::<Self>(), cx);
                }
            }
            Act::RevealExtension => {
                if let Some(Modal::Extension(x)) = &self.modal
                    && let Some(p) = &x.path
                {
                    url_handler::reveal_in_finder(p);
                    self.say("Revealed extension folder — drag it into your browser");
                }
            }
            Act::ToggleClaudeRule => {
                if let Some(Modal::Extension(x)) = &mut self.modal {
                    x.toggle_claude();
                }
            }

            Act::Setup(what) => self.extension(what),
            Act::RestoreBrowser => match url_handler::request_restore_default_browser() {
                Ok(s) => self.say(s),
                Err(e) => self.say(format!("Error: {e}")),
            },
            Act::Star => {
                self.starred = true;
                if self.demo {
                    return self.say("Starred superultrainc/sup");
                }
                self.spawn(cx, github::star_sup_repo, |this, res, cx| {
                    if res.is_err() {
                        // Some tokens may not star; the page still can.
                        this.starred = false;
                        this.browse(github::SUP_REPO_URL, cx);
                    } else {
                        this.say("Starred superultrainc/sup");
                    }
                });
            }
            Act::Releases => self.browse(&format!("{}/releases", github::SUP_REPO_URL), cx),
            Act::SignIn => self.start_sign_in(cx),
            Act::CancelSignIn => {
                self.sign_in_id += 1;
                self.sign_in = None;
            }
            Act::SignOut => {
                self.sign_in_id += 1;
                self.sign_in = None;
                github::sign_out_oauth();
                self.prs.clear();
                self.filtered.clear();
                (self.detail, self.detail_open, self.preview) = (None, false, false);
                (self.loading, self.refreshing) = (false, false);
                self.error = Some("not signed in to GitHub — sign in to continue".into());
            }
            Act::Quit => cx.quit(),
        }
    }

    pub fn set_theme(&mut self, id: &str, cx: &mut Cx) {
        let dark = current_theme().is_dark;
        set_theme_by_id(id);
        if current_theme().is_dark != dark {
            self.recolor(cx);
        }
    }

    fn step_mark(&mut self, by: isize, threads: bool, cx: &mut Cx) {
        let Some(d) = self.open().map(|v| &v.diff) else {
            return;
        };
        let marks = if threads {
            &d.thread_marks
        } else {
            &d.file_marks
        };
        let y = cx.scroll_offset("diff").y;
        // Threads stop a little below the top, so the line they are on shows.
        let lead = if threads { 63.0 } else { 0.0 };
        let mut ys = marks.iter().map(|&m| (d.tops[m] - lead).max(0.0));
        let to = if by > 0 {
            ys.find(|t| *t > y + 1.0)
        } else {
            ys.rev().find(|t| *t < y - 1.0)
        };
        if let Some(to) = to {
            cx.scroll_to("diff", pt(0.0, to), false);
        }
    }

    pub fn open_gallery(&mut self, target: &str, cx: &mut Cx) {
        if !self.detail_open {
            // A picture in the preview pane opens the PR, then itself.
            self.run(Act::OpenPr(PrTab::Conversation), cx);
        }
        let demo = self.demo;
        let Some(v) = self.open() else { return };
        let mut jobs = Vec::new();
        if let Some(d) = &v.detail {
            jobs.extend(detail_images(d, current_theme().is_dark));
        }
        let (base, head) = resolve_diff_refs(&v.pr, v.detail.as_deref());
        jobs.extend(collect_diff_image_jobs(
            &v.pr,
            &base,
            &head,
            &v.diff.files,
            demo,
        ));
        let mut seen = HashSet::new();
        let images: Vec<(String, String)> = jobs
            .into_iter()
            .filter(|j| j.key == target || !is_inline_badge_image(&j.alt, &j.key))
            .filter(|j| seen.insert(j.key.clone()))
            .map(|j| (j.key, j.alt))
            .collect();
        if images.is_empty() {
            return self.say("No images in this pull request");
        }
        if images
            .iter()
            .any(|(k, _)| !matches!(self.images.get(k), Some(ImageState::Ready(_))))
        {
            self.files_shown(cx);
        }
        let index = images.iter().position(|(k, _)| k == target).unwrap_or(0);
        if let Some(v) = self.open_mut() {
            v.gallery = Some(Gallery { images, index });
        }
        cx.blur();
    }

    // ---- Threads ----

    fn shown_thread(&self, key: &str) -> Option<(PR, ReviewThread)> {
        let v = self.detail.as_ref()?;
        let t = v
            .detail
            .as_ref()?
            .review_threads
            .nodes
            .iter()
            .find(|t| crate::diff::thread_key(t) == key)?;
        Some((v.pr.clone(), t.clone()))
    }

    fn thread_ui(&mut self, pr: &PR, key: &str) -> &mut crate::app::ThreadUi {
        self.threads
            .entry(format!("{}\n{key}", pr.key()))
            .or_default()
    }

    pub fn set_reply(&mut self, key: &str, text: &str) {
        let Some(pr) = self.detail.as_ref().map(|v| v.pr.clone()) else {
            return;
        };
        self.thread_ui(&pr, key).reply = text.to_string();
        // The field grows with its text.
        self.thread_gen += 1;
    }

    fn send_reply(&mut self, key: String, cx: &mut Cx) {
        let Some((pr, t)) = self.shown_thread(&key).filter(|(_, t)| !t.id.is_empty()) else {
            return;
        };
        let ui = self.thread_ui(&pr, &key);
        let body = ui.reply.trim().to_string();
        if ui.sending || body.is_empty() {
            return;
        }
        ui.sending = true;
        self.thread_gen += 1;
        self.status = None;
        if self.demo {
            let author = Some(Actor {
                login: self.user.clone(),
            });
            let reply = Comment {
                author,
                body,
                created_at: Some(chrono::Utc::now()),
                ..Default::default()
            };
            return self.reply_sent(pr, t.id, key, Ok((reply, false)), cx);
        }
        let id = t.id.clone();
        self.spawn(
            cx,
            move || github::reply_to_thread(&id, &body),
            move |this, res, cx| {
                this.reply_sent(pr, t.id, key, res, cx);
            },
        );
    }

    fn reply_sent(
        &mut self,
        pr: PR,
        id: String,
        key: String,
        res: Result<(Comment, bool)>,
        cx: &mut Cx,
    ) {
        let ui = self.thread_ui(&pr, &key);
        ui.sending = false;
        match res {
            Ok((reply, pending)) => {
                ui.reply.clear();
                let n = pr.number;
                self.say(match pending {
                    true => {
                        format!("Reply on PR #{n} is in your pending review, not published yet")
                    }
                    false => format!("Replied on PR #{n}"),
                });
                self.change_thread(&pr, &id, |t| t.add_reply(reply), cx);
            }
            Err(e) => self.say(format!("Error: {e}")),
        }
        self.thread_gen += 1;
    }

    fn resolve(&mut self, key: String, on: bool, cx: &mut Cx) {
        let Some((pr, t)) = self.shown_thread(&key).filter(|(_, t)| !t.id.is_empty()) else {
            return;
        };
        let ui = self.thread_ui(&pr, &key);
        if std::mem::replace(&mut ui.resolving, true) {
            return;
        }
        self.thread_gen += 1;
        self.status = None;
        let id = t.id.clone();
        let demo = self.demo;
        let work = move || {
            if demo {
                Ok(())
            } else {
                github::set_thread_resolved(&id, on)
            }
        };
        self.spawn(cx, work, move |this, res, cx| {
            let ui = this.thread_ui(&pr, &key);
            ui.resolving = false;
            match res {
                Ok(()) => {
                    // GitHub folds a thread once it is resolved.
                    ui.collapsed = None;
                    this.change_thread(&pr, &t.id, |t| t.is_resolved = on, cx);
                }
                Err(e) => this.say(format!("Error: {e}")),
            }
            this.thread_gen += 1;
        });
    }

    /// Applies what GitHub accepted to every copy, then asks it for the truth.
    fn change_thread(
        &mut self,
        pr: &PR,
        id: &str,
        change: impl FnOnce(&mut ReviewThread),
        cx: &mut Cx,
    ) {
        self.change_detail(&pr.key(), |d| {
            if let Some(t) = d.review_threads.nodes.iter_mut().find(|t| t.id == id) {
                change(t);
            }
        });
        // So the next fetch is applied even if GitHub answers as it did before.
        if let Some(e) = self.pr_cache.get_mut(&pr.key()) {
            e.detail_fp = 0;
        }
        self.fetch_detail(pr.clone(), true, cx);
    }

    fn change_detail(&mut self, key: &str, change: impl FnOnce(&mut PrDetail)) {
        let open = self
            .detail
            .as_ref()
            .filter(|v| v.pr.key() == key)
            .and_then(|v| v.detail.clone());
        let Some(d) = open.or_else(|| self.details.get(key).cloned()) else {
            return;
        };
        let mut new = (*d).clone();
        change(&mut new);
        let new = Arc::new(new);
        self.details.insert(key.to_string(), new.clone());
        if let Some(v) = self.detail.as_mut().filter(|v| v.pr.key() == key) {
            v.detail = Some(new);
        }
    }

    fn change_pr(&mut self, pr: &PR, change: impl Fn(&mut PR)) {
        self.prs.iter_mut().filter(|p| p.same(pr)).for_each(&change);
        if let Some(v) = self.detail.as_mut().filter(|v| v.pr.same(pr)) {
            change(&mut v.pr);
        }
    }

    fn remove_pr(&mut self, pr: &PR) {
        self.prs.retain(|p| !p.same(pr));
        self.filter.sync_repo_list(&self.prs);
    }

    fn list_changed(&mut self, pr: &PR, cx: &mut Cx) {
        sort_prs(&mut self.prs, self.sort);
        self.refilter(true, cx);
        if !self.demo {
            self.save_prs_soon(cx);
            if self.detail.as_ref().is_some_and(|v| v.pr.same(pr)) {
                self.fetch_detail(pr.clone(), true, cx);
            }
        }
    }

    // ---- Merge, review, close ----

    fn open_merge(&mut self, method: Option<&str>, cx: &mut Cx) {
        let Some(pr) = self.current_pr() else { return };
        let key = pr.key();
        if self.merging.contains(&key) {
            return self.say(format!("#{} is already merging", pr.number));
        }
        if self.demo {
            self.load_demo_detail(&key);
        } else if !self.details.contains(&key) {
            self.fetch_detail(pr.clone(), false, cx);
        }
        let mut m = MergeState::new(pr, self.details.get(&key).map(|d| &**d));
        if let Some(id) = method {
            m.method = id.to_string();
        }
        self.status = None;
        self.show(Modal::Merge(m), cx);
    }

    pub fn confirm_merge(&mut self, cx: &mut Cx) {
        let Some(Modal::Merge(m)) = &self.modal else {
            return;
        };
        let Some(d) = self.details.get(&m.pr.key()).cloned() else {
            return;
        };
        if m.blocked(Some(&d)).is_some() {
            return;
        }
        let Some(method) = m.selected(Some(&d)) else {
            return;
        };
        let m = m.clone();
        self.modal = None;
        let pr = m.pr.clone();
        self.merging.insert(pr.key());
        self.say(format!("Merging #{}…", pr.number));
        let (demo, auto) = (self.demo, m.auto);
        let work = move || {
            if demo {
                // About as long as GitHub takes, so the demo shows the merge in progress.
                std::thread::sleep(Duration::from_millis(1500));
                return Ok(github::MergeOutcome {
                    delete_ref: None,
                    queued: false,
                });
            }
            github::merge_pr(&m.pr, &d, method.id, m.delete_branch, m.auto, m.admin)
        };
        self.spawn(cx, work, move |this, res, cx| {
            this.merging.remove(&pr.key());
            let label = method.label.to_lowercase();
            match res {
                Err(e) => return this.say(format!("Error: {e}")),
                Ok(o) if o.queued => {
                    this.change_pr(&pr, |p| p.is_in_merge_queue = true);
                    this.say(format!("Added #{} to the merge queue", pr.number));
                }
                Ok(_) if auto => {
                    this.change_pr(&pr, |p| p.auto_merge_request = Some(serde_json::json!({})));
                    this.say(format!("Auto-merge enabled for #{} ({label})", pr.number));
                }
                Ok(o) => {
                    this.remove_pr(&pr);
                    this.change_detail(&pr.key(), |d| d.state = "MERGED".into());
                    this.say(format!("Merged #{} ({label})", pr.number));
                    if let Some(branch) = o.delete_ref {
                        let of = pr.clone();
                        this.spawn(
                            cx,
                            move || github::delete_branch(&of, &branch),
                            |this, res, _| {
                                if let Err(e) = res {
                                    this.say(format!("Error: {e}"));
                                }
                            },
                        );
                    }
                }
            }
            this.list_changed(&pr, cx);
        });
    }

    pub fn confirmed(&mut self, what: Confirm, pr: PR, cx: &mut Cx) {
        self.modal = None;
        let demo = self.demo;
        let of = pr.clone();
        self.say(format!("Updating #{}…", pr.number));
        let work = move || match what {
            _ if demo => Ok(()),
            Confirm::Approve => github::submit_review("approve", &of, ""),
            Confirm::Close => github::close_pr(&of),
            Confirm::Draft => github::set_draft(&of, true),
            Confirm::Ready => github::set_draft(&of, false),
        };
        self.spawn(cx, work, move |this, res, cx| {
            if let Err(e) = res {
                return this.say(format!("Error: {e}"));
            }
            let n = pr.number;
            match what {
                Confirm::Approve => {
                    this.change_pr(&pr, |p| p.review_decision = Some("APPROVED".into()));
                    this.say(format!("Approved PR #{n}"));
                }
                Confirm::Close => {
                    this.remove_pr(&pr);
                    this.change_detail(&pr.key(), |d| d.state = "CLOSED".into());
                    this.say(format!("Closed #{n}"));
                }
                Confirm::Draft | Confirm::Ready => {
                    let draft = what == Confirm::Draft;
                    this.change_pr(&pr, |p| p.is_draft = draft);
                    this.change_detail(&pr.key(), |d| d.is_draft = draft);
                    this.say(if draft {
                        format!("Converted #{n} to draft")
                    } else {
                        format!("Marked #{n} ready for review")
                    });
                }
            }
            this.list_changed(&pr, cx);
        });
    }

    fn approve_runs(&mut self, cx: &mut Cx) {
        let Some(v) = self.open() else { return };
        let pr = v.pr.clone();
        let ids = v
            .detail
            .as_ref()
            .map(|d| d.runs_awaiting_approval())
            .unwrap_or_default();
        if ids.is_empty() || !self.approving.insert(pr.key()) {
            return;
        }
        self.status = None;
        let (demo, n, of) = (self.demo, ids.len(), pr.clone());
        let work = move || {
            if demo {
                Ok(())
            } else {
                github::approve_workflow_runs(&of, &ids)
            }
        };
        self.spawn(cx, work, move |this, res, cx| {
            this.approving.remove(&pr.key());
            if let Err(e) = res {
                return this.say(format!("Error: {e}"));
            }
            this.change_detail(&pr.key(), PrDetail::queue_approved_runs);
            this.say(match n {
                1 => format!("Approved workflow on #{}", pr.number),
                n => format!("Approved {n} workflows on #{}", pr.number),
            });
            // GitHub takes a moment to queue the approved runs.
            this.after(cx, 2000, move |this, cx| this.fetch_detail(pr, false, cx));
        });
    }

    fn open_comment(&mut self, kind: Write, cx: &mut Cx) {
        let Some(pr) = self.current_pr() else { return };
        let draft = self
            .drafts
            .get(&draft_key(kind, &pr))
            .cloned()
            .unwrap_or_default();
        let people = if self.demo {
            demo_candidates()
        } else {
            Vec::new()
        };
        let mut c = CommentState {
            kind,
            pr: pr.clone(),
            body: draft,
            people: Vec::new(),
            matches: Vec::new(),
            caret: 0,
        };
        c.set_people(
            people,
            self.details.get(&pr.key()).map(|d| &**d),
            &self.user,
        );
        self.status = None;
        self.show(Modal::Comment(c), cx);
        if !self.demo {
            let of = pr.clone();
            let work = move || {
                let known = load_cached_people(&of.repository.owner.login);
                if known.is_empty() {
                    fetch_people(&of)
                } else {
                    Ok(known)
                }
            };
            self.spawn(cx, work, move |this, res, _| {
                let Ok(people) = res else { return };
                let d = this.details.get(&pr.key()).cloned();
                if let Some(Modal::Comment(c)) = &mut this.modal {
                    c.set_people(people, d.as_deref(), &this.user);
                }
            });
        }
    }

    pub fn send_comment(&mut self, cx: &mut Cx) {
        let Some(Modal::Comment(c)) = &self.modal else {
            return;
        };
        let (kind, pr, body) = (c.kind, c.pr.clone(), c.body.trim().to_string());
        if body.is_empty() {
            return;
        }
        self.modal = None;
        cx.blur();
        let done = match kind {
            Write::Comment => format!("Commented on PR #{}", pr.number),
            Write::RequestChanges => format!("Requested changes on PR #{}", pr.number),
        };
        if self.demo {
            self.drafts.remove(&draft_key(kind, &pr));
            return self.say(done);
        }
        self.say(format!("Sending to #{}…", pr.number));
        // Kept until GitHub has it, so a failure doesn't lose the text.
        self.drafts.insert(draft_key(kind, &pr), body.clone());
        let of = pr.clone();
        let action = if kind == Write::Comment {
            "comment"
        } else {
            "request-changes"
        };
        self.spawn(
            cx,
            move || github::submit_review(action, &of, &body),
            move |this, res, cx| match res {
                Ok(()) => {
                    this.drafts.remove(&draft_key(kind, &pr));
                    if kind == Write::RequestChanges {
                        this.change_pr(&pr, |p| {
                            p.review_decision = Some("CHANGES_REQUESTED".into())
                        });
                    }
                    this.say(done);
                    this.list_changed(&pr, cx);
                }
                Err(e) => this.say(format!("Error: {e}")),
            },
        );
    }

    // ---- Reviewers and labels ----

    fn open_reviewers(&mut self, cx: &mut Cx) {
        let Some(pr) = self.current_pr() else { return };
        let mut s = PeopleState::reviewers(
            pr.clone(),
            self.details.get(&pr.key()).map(|d| &**d),
            if self.demo {
                demo_candidates()
            } else {
                Vec::new()
            },
        );
        s.loading = !self.demo;
        self.show(Modal::People(s), cx);
        if self.demo {
            return;
        }
        let (of, org) = (pr.clone(), pr.repository.owner.login.clone());
        let saved_for = pr.clone();
        self.spawn(
            cx,
            move || load_cached_people(&org),
            move |this, people, _| {
                let d = this.details.get(&saved_for.key()).cloned();
                if let Some(Modal::People(s)) = &mut this.modal
                    && (s.loading && !s.labels && s.pr.same(&saved_for))
                {
                    s.set_options(people, d.as_deref());
                }
            },
        );
        self.spawn(
            cx,
            move || fetch_people(&of),
            move |this, res, _| {
                let d = this.details.get(&pr.key()).cloned();
                let Some(Modal::People(s)) = &mut this.modal else {
                    return;
                };
                if s.labels || !s.pr.same(&pr) {
                    return;
                }
                s.loading = false;
                match res {
                    Ok(people) => s.set_options(people, d.as_deref()),
                    Err(e) => s.err = Some(e.to_string()),
                }
            },
        );
    }

    fn open_labels(&mut self, cx: &mut Cx) {
        let Some(pr) = self.current_pr() else { return };
        let Some(d) = self.details.get(&pr.key()).cloned() else {
            return;
        };
        let mut s = PeopleState::labels(pr.clone(), &d);
        let known = if self.demo {
            Some(demo_labels())
        } else {
            self.labels.get(&repo_slug(&pr)).cloned()
        };
        if let Some(l) = known {
            s.set_labels(l);
        }
        self.show(Modal::People(s), cx);
        self.fetch_labels(&pr, cx);
    }

    pub fn labels_arrived(&mut self, repo: &str, res: Result<Vec<RepoLabel>>) {
        let open = match &mut self.modal {
            Some(Modal::People(s)) if s.labels && repo_slug(&s.pr) == repo => Some(s),
            _ => None,
        };
        match res {
            Ok(labels) => {
                if let Some(s) = open {
                    s.set_labels(labels.clone());
                }
                self.labels.insert(repo.to_string(), labels);
            }
            Err(e) => {
                self.labels_fetched.remove(repo);
                if let Some(s) = open {
                    (s.loading, s.err) = (false, Some(e.to_string()));
                }
            }
        }
    }

    pub fn save_people(&mut self, cx: &mut Cx) {
        let Some(Modal::People(mut s)) = self.modal.take() else {
            return;
        };
        cx.blur();
        let (mut add, mut remove) = s.changes();
        if add.is_empty() && remove.is_empty() {
            // Return on a row with nothing ticked picks that row.
            if let Some(c) = s.visible().get(s.cursor) {
                s.selected.insert(c.id.clone());
                (add, remove) = s.changes();
            }
        }
        if add.is_empty() && remove.is_empty() {
            return;
        }
        let labels = s.labels;
        let pr = s.pr;
        let mut parts = Vec::new();
        if !add.is_empty() {
            parts.push(format!(
                "{} {}",
                if labels { "added" } else { "requested" },
                add.join(", ")
            ));
        }
        if !remove.is_empty() {
            parts.push(format!("removed {}", remove.join(", ")));
        }
        self.say(format!(
            "{}: {}",
            if labels { "Labels" } else { "Reviewers" },
            parts.join("; ")
        ));
        self.change_detail(&pr.key(), |d| {
            if labels {
                let on = &mut d.labels.nodes;
                on.retain(|l| !remove.contains(&l.name));
                let color = |n: &String| s.colors.get(n).cloned().unwrap_or_default();
                on.extend(add.iter().map(|n| Label {
                    name: n.clone(),
                    color: color(n),
                }));
            } else {
                change_reviewers(d, &add, &remove);
            }
        });
        if self.demo {
            return;
        }
        let of = pr.clone();
        let work = move || match labels {
            true => github::save_labels(&of, &add, &remove),
            false => github::save_reviewers(&of, &add, &remove),
        };
        self.spawn(cx, work, move |this, res, cx| {
            if let Err(e) = res {
                this.say(format!("Error: {e}"));
            }
            // The guess above may not match, so the answer always replaces it.
            if let Some(e) = this.pr_cache.get_mut(&pr.key()) {
                e.detail_fp = 0;
            }
            this.fetch_detail(pr, true, cx);
        });
    }

    // ---- Other apps ----

    fn checkout(&mut self, cx: &mut Cx) {
        let Some(pr) = self.current_pr() else { return };
        let n = pr.number;
        if self.demo {
            let (branch, repo) = (&pr.head_ref_name, &pr.repository.name);
            return self.say(format!(
                "Checked out #{n} ({branch}) in ~/Development/{repo}"
            ));
        }
        self.say(format!("Checking out #{n}…"));
        let work = move || {
            let dir = github::checkout_pr(&pr)?;
            github::write_selection_if_env(&dir);
            anyhow::Ok(dir)
        };
        self.spawn(cx, work, move |this, res, _| {
            this.say(match res {
                Ok(dir) => format!("Checked out #{n} at {}", dir.display()),
                Err(e) => format!("Error: {e}"),
            });
        });
    }

    /// Opens the PR in a terminal or agent app: `to`, which E then uses too, or the last one.
    fn open_in(&mut self, to: Option<OpenIn>, cx: &mut Cx) {
        let Some(pr) = self.current_pr() else { return };
        let Some(to) = to.or_else(OpenIn::preferred) else {
            return self.say("Error: install Rex, Herdr or T3 Code, then restart Sup");
        };
        if self.demo {
            return self.say(format!("Opened #{} in {}", pr.number, to.name()));
        }
        let key = pr.key();
        if !self.opening_in.insert(key.clone()) {
            return;
        }
        self.say(format!("Opening #{} in {}…", pr.number, to.name()));
        self.spawn(
            cx,
            move || to.open(&pr).inspect(|_| to.save_preferred()),
            move |this, res, _| {
                this.opening_in.remove(&key);
                this.say(res.unwrap_or_else(|e| format!("Error: {e}")));
            },
        );
    }

    // ---- Feedback ----

    pub fn send_feedback(&mut self, cx: &mut Cx) {
        let demo = self.demo;
        let Some(Modal::Feedback(f)) = &mut self.modal else {
            return;
        };
        if f.sending {
            return;
        }
        let title = f.title.trim().to_string();
        if title.is_empty() {
            f.err = Some("Please enter a short summary".into());
            return cx.focus("fb-title");
        }
        (f.sending, f.err) = (true, None);
        let (cat, details) = (CATEGORIES[f.category], f.details.clone());
        let work = move || {
            if demo {
                std::thread::sleep(Duration::from_millis(700));
                return Ok((0, String::new()));
            }
            github::create_sup_feedback_issue(env!("CARGO_PKG_VERSION"), cat, &title, &details)
        };
        self.spawn(cx, work, move |this, res, cx| match res {
            Ok((n, url)) => {
                this.modal = None;
                this.feedback_draft = None;
                cx.blur();
                if demo {
                    return this.say("Demo mode — feedback issue simulated");
                }
                general().set(&[Item::Text(&url)]);
                this.say(format!(
                    "Feedback submitted (#{n} in superultrainc/sup) — link copied"
                ));
            }
            Err(e) => match &mut this.modal {
                Some(Modal::Feedback(f)) => (f.sending, f.err) = (false, Some(e.to_string())),
                _ => this.say(format!("Error: {e}")),
            },
        });
    }

    // ---- Signing in ----

    fn start_sign_in(&mut self, cx: &mut Cx) {
        self.sign_in_id += 1;
        let id = self.sign_in_id;
        self.sign_in = Some(SignIn::Requesting);
        self.spawn(cx, github::start_device_flow, move |this, res, cx| {
            if this.sign_in_id != id {
                return;
            }
            let start = match res {
                Ok(s) => s,
                Err(e) => return this.sign_in = Some(SignIn::Failed(e.to_string())),
            };
            general().set(&[Item::Text(&start.user_code)]);
            this.browse(&start.verification_uri, cx);
            this.sign_in = Some(SignIn::Waiting {
                code: start.user_code,
                uri: start.verification_uri,
            });
            let until = Instant::now() + Duration::from_secs(start.expires_in);
            this.poll_sign_in(id, start.device_code, start.interval.max(5), until, cx);
        });
    }

    fn poll_sign_in(&mut self, id: u64, code: String, wait: u64, until: Instant, cx: &mut Cx) {
        self.after(cx, wait * 1000, move |this, cx| {
            if this.sign_in_id != id {
                return;
            }
            let expired = || {
                Some(SignIn::Failed(
                    "Code expired — click Sign in to request a new one.".into(),
                ))
            };
            if Instant::now() >= until {
                return this.sign_in = expired();
            }
            let ask = code.clone();
            this.spawn(
                cx,
                move || github::poll_device_flow(&ask),
                move |this, res, cx| {
                    use github::DevicePollResult::*;
                    if this.sign_in_id != id {
                        return;
                    }
                    match res {
                        Pending => this.poll_sign_in(id, code, wait, until, cx),
                        SlowDown(next) => {
                            this.poll_sign_in(id, code, next.max(wait + 5), until, cx)
                        }
                        Authorized(_) => {
                            (this.sign_in, this.error, this.loading) = (None, None, true);
                            this.say("Signed in to GitHub");
                            this.start_refresh(cx);
                        }
                        Expired => this.sign_in = expired(),
                        Denied => this.sign_in = None,
                        Error(e) => this.sign_in = Some(SignIn::Failed(e)),
                    }
                },
            );
        });
    }
}

pub fn draft_key(kind: Write, pr: &PR) -> String {
    format!("{kind:?} {}", pr.key())
}

fn change_reviewers(d: &mut PrDetail, add: &[String], remove: &[String]) {
    let gone = |r: &RequestedReviewer| {
        remove.iter().any(|id| {
            *id == r.login || (!r.slug.is_empty() && id.rsplit('/').next() == Some(&r.slug))
        })
    };
    d.review_requests
        .nodes
        .retain(|n| !n.requested_reviewer.as_ref().is_some_and(gone));
    for id in add {
        let r = match id.split_once('/') {
            Some((_, slug)) => RequestedReviewer {
                login: String::new(),
                name: slug.into(),
                slug: slug.into(),
            },
            None => RequestedReviewer {
                login: id.clone(),
                ..Default::default()
            },
        };
        d.review_requests.nodes.push(ReviewRequest {
            requested_reviewer: Some(r),
        });
    }
}

fn demo_candidates() -> Vec<ReviewerCandidate> {
    [
        ("aparker", "Alex Parker"),
        ("kdubois", "Klara Dubois"),
        ("jrivera99", "Javier Rivera"),
        ("sam_patel", "Sam Patel"),
        ("tnguyen-eng", "Thanh Nguyen"),
        ("dwalsh", "Declan Walsh"),
        ("elena-k", "Elena Kovaleva"),
        ("kestrel-labs/core-audio", "Core Audio"),
        ("kestrel-labs/infra", "Infra"),
    ]
    .iter()
    .enumerate()
    .map(|(i, (id, name))| ReviewerCandidate {
        id: id.to_string(),
        name: name.to_string(),
        team: id.contains('/'),
        suggested: i < 2,
    })
    .collect()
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

/// Everyone who can review, kept for next time.
fn fetch_people(pr: &PR) -> Result<Vec<ReviewerCandidate>> {
    github::fetch_reviewer_candidates(pr)
        .inspect(|people| save_cached_people(&pr.repository.owner.login, people))
}
