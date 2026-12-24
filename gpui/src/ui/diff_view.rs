//! Virtualized syntax-highlighted diff view (unified & side-by-side split) with file tree sidebar
//! and inline review threads, styled in Cinder Peak.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnimationExt, AnyElement, Context, FontStyle, FontWeight, HighlightStyle, InteractiveElement,
    IntoElement, ListAlignment, ListOffset, ListState, ObjectFit, ParentElement, Rgba,
    ScrollStrategy, SpringAnimation, SpringConfig, Styled, UniformListScrollHandle, Window, div,
    img, list, prelude::*, px, uniform_list,
};

use crate::assets::{check_icon, comment_icon, expand_icon, spinner_icon};
use crate::diffparse::{DiffFile, DiffLine, DiffLineKind};
use crate::highlight::span_color;
use crate::images::{
    ImageEntry, diff_file_image_urls, is_previewable_image_path, resolve_diff_refs,
};
use crate::model::{PrDetail, ReviewThread, login};
use crate::theme::{TRANSPARENT, current_theme, hex, with_alpha};
use crate::ui::SupApp;
use crate::ui::diff_line::{DiffLineEl, Half, Side};
use crate::ui::pr_view::rel_time;
use crate::ui::row_hints::keep_row_hints;
use crate::ui::squircle::squircle_surface;
use crate::ui::text_input::{FieldStyle, InputId, TextInputState, text_field};
use crate::ui::threads::{ThreadUi, thread_key};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DiffLayout {
    Auto,
    Split,
    Unified,
}

impl DiffLayout {
    pub fn cycle(self) -> Self {
        match self {
            DiffLayout::Auto => DiffLayout::Split,
            DiffLayout::Split => DiffLayout::Unified,
            DiffLayout::Unified => DiffLayout::Auto,
        }
    }

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            DiffLayout::Auto => "Auto",
            DiffLayout::Split => "Split",
            DiffLayout::Unified => "Unified",
        }
    }
}

const FILE_TREE_W: f32 = 244.0;

#[derive(Clone)]
pub enum DiffRow {
    FileHeader {
        file_idx: usize,
        collapsed: bool,
        thread_count: usize,
    },
    FileNotice {
        file_idx: usize,
        message: String,
    },
    ImagePreview {
        file_idx: usize,
    },
    HunkSep {
        gap: usize,
        header: String,
    },
    UnifiedLine {
        file_idx: usize,
        hunk_idx: usize,
        line_idx: usize,
    },
    SplitLine {
        file_idx: usize,
        hunk_idx: usize,
        left_idx: Option<usize>,
        right_idx: Option<usize>,
    },
    ReviewThreadCard {
        thread: ReviewThread,
        label: String,
        split_side: Option<bool>, // Some(true) = left pane, Some(false) = right pane, None = full width
    },
    Spacer,
}

#[derive(Clone)]
pub enum FileTreeRow {
    DirHeader(String),
    File {
        file_idx: usize,
        name: String,
        thread_count: usize,
    },
}

pub struct DiffViewState {
    pub files: Arc<Vec<DiffFile>>,
    pub loading: bool,
    pub err: Option<String>,
    pub layout: DiffLayout,
    pub wrap: bool,
    pub collapsed: HashMap<String, bool>,
    pub rows: Vec<DiffRow>,
    pub file_marks: Vec<usize>,
    pub thread_marks: Vec<usize>,
    pub tree_rows: Vec<FileTreeRow>,
    pub file_to_tree_row: Vec<usize>,
    pub list_state: ListState,
    pub file_tree_scroll: UniformListScrollHandle,
    pub last_tree_file: Cell<usize>,
    pub last_split: bool,
    /// The layout setting as last drawn, to tell a flip by width from a chosen one.
    drawn_layout: DiffLayout,
    /// Changes when the width flips the Auto layout: a new spring starts at its target.
    thumb_epoch: usize,
    /// List width the unmeasured rows were last given a height at.
    hinted_width: Rc<Cell<f32>>,
}

/// Height assumed for a row not measured yet: one line of code.
const ROW_HINT: gpui::Pixels = px(21.0);

impl DiffViewState {
    pub fn new(files: Option<Arc<Vec<DiffFile>>>, loading: bool) -> Self {
        Self {
            files: files.unwrap_or_else(|| Arc::new(Vec::new())),
            loading,
            err: None,
            layout: DiffLayout::Auto,
            wrap: true,
            collapsed: HashMap::new(),
            rows: Vec::new(),
            file_marks: Vec::new(),
            thread_marks: Vec::new(),
            tree_rows: Vec::new(),
            file_to_tree_row: Vec::new(),
            list_state: ListState::new(0, ListAlignment::Top, px(360.0)),
            file_tree_scroll: UniformListScrollHandle::new(),
            last_tree_file: Cell::new(0),
            last_split: false,
            drawn_layout: DiffLayout::Auto,
            thumb_epoch: 0,
            hinted_width: Default::default(),
        }
    }

    pub fn is_split(&self, main_width: f32) -> bool {
        match self.layout {
            DiffLayout::Split => true,
            DiffLayout::Unified => false,
            DiffLayout::Auto => main_width >= 940.0,
        }
    }

    pub fn is_file_collapsed(&self, f: &DiffFile) -> bool {
        if let Some(&c) = self.collapsed.get(f.path()) {
            return c;
        }
        f.is_generated() || f.line_count() > 1500
    }

    pub fn rebuild_rows(&mut self, detail: Option<&PrDetail>, split: bool) {
        let old_len = self.rows.len();
        let old_split = self.last_split;
        let prev_top = self.list_state.logical_scroll_top();
        let prev_file = if !self.file_marks.is_empty() && prev_top.item_ix > 0 {
            Some(self.current_file_index())
        } else {
            None
        };
        self.last_split = split;
        let mut rows = Vec::new();
        let mut file_marks = Vec::new();
        let mut thread_marks = Vec::new();

        let all_threads: &[ReviewThread] = detail
            .map(|d| d.review_threads.nodes.as_slice())
            .unwrap_or(&[]);

        // Pre-index non-empty review threads by path once (O(files + threads) instead of O(files * threads)).
        let mut threads_by_path: HashMap<&str, Vec<&ReviewThread>> = HashMap::new();
        for t in all_threads {
            if !t.comments.nodes.is_empty() {
                threads_by_path.entry(t.path.as_str()).or_default().push(t);
            }
        }

        for (fi, f) in self.files.iter().enumerate() {
            if fi > 0 {
                rows.push(DiffRow::Spacer);
            }
            file_marks.push(rows.len());

            let mut file_threads: Vec<&ReviewThread> =
                threads_by_path.get(f.path()).cloned().unwrap_or_default();
            if !f.old_path.is_empty()
                && f.old_path != f.path()
                && let Some(old_ts) = threads_by_path.get(f.old_path.as_str())
            {
                file_threads.extend(old_ts.iter().copied());
            }
            let collapsed = self.is_file_collapsed(f);

            rows.push(DiffRow::FileHeader {
                file_idx: fi,
                collapsed,
                thread_count: file_threads.len(),
            });

            let is_img = is_previewable_image_path(f.path())
                || (!f.old_path.is_empty() && is_previewable_image_path(&f.old_path));

            if f.binary {
                if is_img {
                    if collapsed {
                        rows.push(DiffRow::FileNotice {
                            file_idx: fi,
                            message: "Collapsed (image) — click header or press x to expand"
                                .to_string(),
                        });
                    } else {
                        rows.push(DiffRow::ImagePreview { file_idx: fi });
                    }
                } else {
                    rows.push(DiffRow::FileNotice {
                        file_idx: fi,
                        message: "Binary file not shown".to_string(),
                    });
                }
                continue;
            }
            if f.hunks.is_empty() && !is_img {
                rows.push(DiffRow::FileNotice {
                    file_idx: fi,
                    message: "No content changes".to_string(),
                });
                continue;
            }
            if collapsed {
                let why = if f.is_generated() {
                    "generated file"
                } else if is_img {
                    "image"
                } else {
                    "large diff"
                };
                rows.push(DiffRow::FileNotice {
                    file_idx: fi,
                    message: format!(
                        "Collapsed ({why}, {} lines) — click header or press x to expand",
                        f.line_count()
                    ),
                });
                continue;
            }
            if is_img {
                rows.push(DiffRow::ImagePreview { file_idx: fi });
                if f.hunks.is_empty() {
                    continue;
                }
            }

            // Index review threads by (is_left, line_no)
            let mut by_line: HashMap<(bool, usize), Vec<&ReviewThread>> = HashMap::new();
            let mut outdated: Vec<&ReviewThread> = Vec::new();
            for t in &file_threads {
                if let Some(ln) = t.line
                    && ln > 0
                {
                    by_line
                        .entry((t.diff_side == "LEFT", ln as usize))
                        .or_default()
                        .push(*t);
                } else {
                    outdated.push(*t);
                }
            }
            let mut placed: HashSet<(bool, usize)> = HashSet::new();

            for t in outdated {
                let label = match t.original_line {
                    Some(l) => format!("Outdated · was line {l}"),
                    None => "Outdated".to_string(),
                };
                thread_marks.push(rows.len());
                rows.push(DiffRow::ReviewThreadCard {
                    thread: t.clone(),
                    label,
                    split_side: None,
                });
            }

            let use_split = split && f.status != "added" && f.status != "deleted";
            let file_base = Path::new(f.path())
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(f.path())
                .to_string();
            let mut place_anchor =
                |left: bool, line_no: u32, rows: &mut Vec<DiffRow>, tmarks: &mut Vec<usize>| {
                    let line_no = line_no as usize;
                    if line_no == 0 || !placed.insert((left, line_no)) {
                        return;
                    }
                    if let Some(ts) = by_line.get(&(left, line_no)) {
                        for t in ts {
                            tmarks.push(rows.len());
                            rows.push(DiffRow::ReviewThreadCard {
                                thread: (*t).clone(),
                                label: format!("{file_base}:{line_no}"),
                                split_side: if use_split { Some(left) } else { None },
                            });
                        }
                    }
                };

            let mut prev_end = 1usize;

            for (hi, h) in f.hunks.iter().enumerate() {
                let gap = h.new_start.saturating_sub(prev_end);
                if gap > 0 || !h.header.is_empty() {
                    rows.push(DiffRow::HunkSep {
                        gap,
                        header: h.header.clone(),
                    });
                }
                prev_end = h.new_start + h.new_count;

                if use_split {
                    let lines = &h.lines;
                    let mut i = 0;
                    while i < lines.len() {
                        if lines[i].kind == DiffLineKind::Context {
                            rows.push(DiffRow::SplitLine {
                                file_idx: fi,
                                hunk_idx: hi,
                                left_idx: Some(i),
                                right_idx: Some(i),
                            });
                            place_anchor(true, lines[i].old_no, &mut rows, &mut thread_marks);
                            place_anchor(false, lines[i].new_no, &mut rows, &mut thread_marks);
                            i += 1;
                            continue;
                        }
                        let del_start = i;
                        while i < lines.len() && lines[i].kind == DiffLineKind::Del {
                            i += 1;
                        }
                        let add_start = i;
                        while i < lines.len() && lines[i].kind == DiffLineKind::Add {
                            i += 1;
                        }
                        let dels = add_start - del_start;
                        let adds = i - add_start;
                        for k in 0..dels.max(adds) {
                            let li = (k < dels).then_some(del_start + k);
                            let ri = (k < adds).then_some(add_start + k);
                            rows.push(DiffRow::SplitLine {
                                file_idx: fi,
                                hunk_idx: hi,
                                left_idx: li,
                                right_idx: ri,
                            });
                            if let Some(l) = li {
                                place_anchor(true, lines[l].old_no, &mut rows, &mut thread_marks);
                            }
                            if let Some(r) = ri {
                                place_anchor(false, lines[r].new_no, &mut rows, &mut thread_marks);
                            }
                        }
                    }
                } else {
                    for (li, l) in h.lines.iter().enumerate() {
                        rows.push(DiffRow::UnifiedLine {
                            file_idx: fi,
                            hunk_idx: hi,
                            line_idx: li,
                        });
                        if l.kind != DiffLineKind::Del {
                            place_anchor(false, l.new_no, &mut rows, &mut thread_marks);
                        }
                        if l.kind != DiffLineKind::Add {
                            place_anchor(true, l.old_no, &mut rows, &mut thread_marks);
                        }
                    }
                }
            }

            // Any threads whose line fell outside the diff hunks still show at the end of the file
            let mut remaining: Vec<((bool, usize), Vec<&ReviewThread>)> = by_line
                .into_iter()
                .filter(|(k, _)| !placed.contains(k))
                .collect();
            remaining.sort_by_key(|((_, ln), _)| *ln);
            for ((_, ln), ts) in remaining {
                for t in ts {
                    thread_marks.push(rows.len());
                    rows.push(DiffRow::ReviewThreadCard {
                        thread: t.clone(),
                        label: format!("Line {ln}"),
                        split_side: None,
                    });
                }
            }
        }

        if !rows.is_empty() {
            rows.push(DiffRow::Spacer);
        }

        // Precompute flat virtualized file-tree rows + thread counts once (O(1) per scroll frame).
        let mut tree_rows = Vec::with_capacity(self.files.len() * 2);
        let mut file_to_tree_row = Vec::with_capacity(self.files.len());
        let mut prev_dir = String::new();
        for (i, f) in self.files.iter().enumerate() {
            let p = Path::new(f.path());
            let dir = p
                .parent()
                .and_then(|d| d.to_str())
                .filter(|d| !d.is_empty() && *d != ".")
                .unwrap_or("")
                .to_string();
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(f.path())
                .to_string();
            if !dir.is_empty() && dir != prev_dir {
                tree_rows.push(FileTreeRow::DirHeader(dir.clone()));
            }
            prev_dir = dir;
            file_to_tree_row.push(tree_rows.len());
            let mut tcount = threads_by_path.get(f.path()).map_or(0, Vec::len);
            if !f.old_path.is_empty() && f.old_path != f.path() {
                tcount += threads_by_path.get(f.old_path.as_str()).map_or(0, Vec::len);
            }
            tree_rows.push(FileTreeRow::File {
                file_idx: i,
                name,
                thread_count: tcount,
            });
        }

        self.rows = rows;
        self.file_marks = file_marks;
        self.thread_marks = thread_marks;
        self.tree_rows = tree_rows;
        self.file_to_tree_row = file_to_tree_row;
        self.list_state
            .reset_with_uniform_height(self.rows.len(), ROW_HINT);
        if prev_top.item_ix > 0 && !self.rows.is_empty() {
            if self.rows.len() == old_len && split == old_split {
                self.list_state.scroll_to(prev_top);
            } else if let Some(fi) = prev_file {
                self.jump_to_file(fi.min(self.file_marks.len().saturating_sub(1)));
            }
        }
    }

    fn thread_rows(&self, key: &str) -> impl Iterator<Item = usize> {
        self.rows
            .iter()
            .enumerate()
            .filter_map(move |(ix, r)| match r {
                DiffRow::ReviewThreadCard { thread, .. } if thread_key(thread) == key => Some(ix),
                _ => None,
            })
    }

    /// A thread changed height; keeps the scroll position, unlike a rebuild.
    pub fn remeasure_thread(&self, key: &str) {
        for ix in self.thread_rows(key) {
            self.list_state.remeasure_items(ix..ix + 1);
        }
    }

    pub fn replace_thread(&mut self, changed: &ReviewThread) {
        let key = thread_key(changed);
        for ix in self.thread_rows(&key).collect::<Vec<_>>() {
            if let DiffRow::ReviewThreadCard { thread, .. } = &mut self.rows[ix] {
                thread.clone_from(changed);
            }
        }
        self.remeasure_thread(&key);
    }

    /// Rebuilds in place, so the refetch after a reply or resolve keeps the scroll position.
    pub fn refresh_rows(&mut self, detail: Option<&PrDetail>) {
        if !self.rows.is_empty() {
            self.rebuild_rows(detail, self.last_split);
        }
    }

    pub fn current_file_index(&self) -> usize {
        if self.file_marks.is_empty() {
            return 0;
        }
        let top = self.list_state.logical_scroll_top().item_ix;
        self.file_marks
            .partition_point(|&mk| mk <= top + 1)
            .saturating_sub(1)
    }

    pub fn jump_to_file(&self, file_idx: usize) {
        if let Some(&row_ix) = self.file_marks.get(file_idx) {
            self.list_state.scroll_to(ListOffset {
                item_ix: row_ix,
                offset_in_item: px(0.0),
            });
        }
    }

    pub fn jump_mark(&self, marks: &[usize], dir: isize) {
        if marks.is_empty() {
            return;
        }
        let top = self.list_state.logical_scroll_top().item_ix;
        let target = if dir > 0 {
            marks.iter().copied().find(|&m| m > top)
        } else {
            marks.iter().rev().copied().find(|&m| m < top)
        };
        if let Some(row_ix) = target {
            self.list_state.scroll_to(ListOffset {
                item_ix: row_ix,
                offset_in_item: px(0.0),
            });
        } else if dir < 0 {
            self.list_state.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.0),
            });
        }
    }

    pub fn scroll_items(&self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let top = self.list_state.logical_scroll_top().item_ix as isize;
        let next = (top + delta).clamp(0, (self.rows.len() - 1) as isize) as usize;
        self.list_state.scroll_to(ListOffset {
            item_ix: next,
            offset_in_item: px(0.0),
        });
    }
}

pub fn render_diff_tab(
    app: &mut SupApp,
    window: &mut Window,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let win_w = window.viewport_size().width.as_f32();
    let Some(view) = app.detail.as_mut() else {
        return div().into_any_element();
    };

    if let Some(err) = view.diff.err.clone()
        && view.diff.files.is_empty()
    {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(current_theme().red_bright)
            .child(err)
            .into_any_element();
    }

    if view.diff.loading && view.diff.files.is_empty() {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(current_theme().amber)
            .child("Loading diff…")
            .into_any_element();
    }

    if view.diff.files.is_empty() {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(current_theme().muted)
            .child("No file changes.")
            .into_any_element();
    }

    let show_tree = win_w >= 1020.0 && view.diff.files.len() > 1;
    let main_w = if show_tree {
        win_w - FILE_TREE_W
    } else {
        win_w
    };
    let want_split = view.diff.is_split(main_w);
    let by_width =
        view.diff.layout == DiffLayout::Auto && view.diff.drawn_layout == DiffLayout::Auto;
    if by_width && !view.diff.rows.is_empty() && view.diff.last_split != want_split {
        view.diff.thumb_epoch += 1;
    }
    view.diff.drawn_layout = view.diff.layout;
    if view.diff.rows.is_empty() || view.diff.last_split != want_split {
        view.diff.rebuild_rows(view.detail.as_deref(), want_split);
    }

    let layout = view.diff.layout;
    let wrap = view.diff.wrap;
    let cur_file = view.diff.current_file_index();
    let list_state = view.diff.list_state.clone();
    let hinted = (list_state.clone(), view.diff.hinted_width.clone());
    let base_ref = view
        .detail
        .as_ref()
        .map(|d| d.base_ref_name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("main")
        .to_string();
    let head_ref = view
        .detail
        .as_ref()
        .map(|d| d.head_ref_name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&view.pr.head_ref_name)
        .to_string();

    let thumb_epoch = view.diff.thumb_epoch;
    let toolbar = render_diff_toolbar(
        &base_ref,
        &head_ref,
        want_split,
        layout,
        wrap,
        thumb_epoch,
        cx,
    );

    let list_el = list(
        list_state,
        cx.processor(move |this, ix: usize, _window, cx| {
            let Some(v) = this.detail.as_ref() else {
                return div().into_any_element();
            };
            let Some(row) = v.diff.rows.get(ix) else {
                return div().into_any_element();
            };
            let files = &v.diff.files;
            let wrap = v.diff.wrap;
            let pr_key = v.pr.key();
            let sizes = this.binary_sizes.get(&pr_key);
            render_diff_row(this, ix, row, files, sizes, wrap, cx)
        }),
    )
    .size_full();

    let is_glass = crate::theme::current_material().is_glass();
    let t = current_theme();
    let tree_len = view.diff.tree_rows.len();
    let active_tree_row = view.diff.file_to_tree_row.get(cur_file).copied();
    let file_tree_scroll = view.diff.file_tree_scroll.clone();
    // Edge-to-edge flush diff canvas (zero outer padding; runs straight to tree & window edges)
    let main_diff = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .when(is_glass, |s| s.rounded_br(px(13.0)))
        .bg(t.diff_bg())
        .child(list_el);
    let main_diff = keep_row_hints(main_diff, hinted.0, hinted.1, ROW_HINT);

    let body = if show_tree {
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_row()
            .overflow_hidden()
            .child(render_file_tree(
                tree_len,
                cur_file,
                active_tree_row,
                &file_tree_scroll,
                &view.diff.last_tree_file,
                cx,
            ))
            .child(main_diff)
            .into_any_element()
    } else {
        main_diff.into_any_element()
    };

    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .child(toolbar)
        .child(body)
        .into_any_element()
}

fn render_diff_toolbar(
    base_ref: &str,
    head_ref: &str,
    is_split: bool,
    layout: DiffLayout,
    wrap: bool,
    thumb_epoch: usize,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let t = current_theme();
    let animate = !crate::theme::is_screenshot_mode();
    let split_active = layout == DiffLayout::Split || (layout == DiffLayout::Auto && is_split);
    let unified_active = !split_active;

    // Sliding 120Hz spring capsule thumb matching All/Mine/Reviews on the main list
    const SEG_W: f32 = 66.0;
    const SEG_GAP: f32 = 2.0;
    let thumb_left = if split_active {
        3.0
    } else {
        3.0 + SEG_W + SEG_GAP
    };

    let thumb_base = div()
        .absolute()
        .top(px(3.0))
        .left(px(thumb_left))
        .w(px(SEG_W))
        .h(px(24.0))
        .rounded(px(12.0))
        .shadow(t.pill_shadow())
        .child(squircle_surface(
            12.0,
            t.pill_active_bg(),
            t.glass_rim,
            None,
        ));

    let sliding_thumb = if animate {
        thumb_base
            .with_spring(
                ("diff-layout-pill-spring", thumb_epoch),
                SpringAnimation::new(SpringConfig::new(420.0, 34.0, 1.0))
                    .to(px(thumb_left))
                    .with_epsilon(0.25),
                |this, left| this.left(left),
            )
            .into_any_element()
    } else {
        thumb_base.into_any_element()
    };

    let seg_btn = |id: &'static str, label: &'static str, active: bool| {
        div()
            .id(id)
            .cursor_pointer()
            .w(px(SEG_W))
            .h(px(24.0))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.5))
            .line_height(px(14.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(if active { t.text_bright } else { t.muted })
            .hover(move |s| s.text_color(t.text_bright))
            .active(|s| s.opacity(0.78))
            .child(label)
    };

    div()
        .w_full()
        .h(px(40.0))
        .px_6()
        .border_b_1()
        .border_color(current_theme().border)
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(11.0))
                .when(is_split, |s| {
                    s.child(div().text_color(t.muted).child("Before"))
                        .child(
                            div()
                                .font_family(crate::fonts::code_font_family())
                                .text_color(t.text_secondary)
                                .child(base_ref.to_string()),
                        )
                        .child(div().text_color(t.faint).child("·"))
                        .child(div().text_color(t.muted).child("After"))
                        .child(
                            div()
                                .font_family(crate::fonts::code_font_family())
                                .text_color(t.text_secondary)
                                .child(head_ref.to_string()),
                        )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_4()
                .child(
                    div()
                        .relative()
                        .p(px(3.0))
                        .rounded(px(15.0))
                        .child(squircle_surface(
                            15.0,
                            t.chrome_surface(),
                            if crate::theme::current_material().is_glass() {
                                TRANSPARENT
                            } else {
                                t.border
                            },
                            None,
                        ))
                        .flex()
                        .items_center()
                        .gap(px(SEG_GAP))
                        .child(sliding_thumb)
                        .child(
                            seg_btn("diff-split", "Split", split_active).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.set_diff_layout(DiffLayout::Split, cx);
                                },
                            )),
                        )
                        .child(seg_btn("diff-unified", "Unified", unified_active).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.set_diff_layout(DiffLayout::Unified, cx);
                            }),
                        )),
                )
                .child(
                    div()
                        .id("diff-wrap-btn")
                        .cursor_pointer()
                        .h(px(24.0))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_xs()
                        .font_weight(gpui::FontWeight::NORMAL)
                        .text_color(t.muted)
                        .hover(move |s| s.text_color(t.text_bright).bg(t.surface_alt))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_diff_wrap(cx);
                        }))
                        .when(wrap, |s| s.child(check_icon(10.5, t.muted)))
                        .child("Wrap"),
                ),
        )
        .into_any_element()
}

fn file_status_color(status: &str) -> Rgba {
    match status {
        "added" => current_theme().green_bright,
        "deleted" => current_theme().red_bright,
        "renamed" => current_theme().purple,
        _ => current_theme().amber,
    }
}

fn binary_size_label_and_color(
    f: &DiffFile,
    sizes: Option<&HashMap<String, crate::github::FileByteSizes>>,
    compact: bool,
) -> Option<(String, Rgba)> {
    if !f.binary {
        return None;
    }
    let t = current_theme();
    let sz = sizes.and_then(|m| m.get(f.path()));
    let fmt = crate::github::format_byte_size;
    match (
        f.status.as_str(),
        sz.and_then(|s| s.before),
        sz.and_then(|s| s.after),
    ) {
        ("added", _, Some(a)) => {
            let lbl = if compact {
                fmt(a)
            } else {
                format!("+{}", fmt(a))
            };
            Some((lbl, if compact { t.green } else { t.green_bright }))
        }
        ("deleted", Some(b), _) => Some((
            format!("−{}", fmt(b)),
            if compact { t.red } else { t.red_bright },
        )),
        (_, Some(b), Some(a)) if !compact => {
            let delta = if a >= b {
                format!(" (+{})", fmt(a - b))
            } else {
                format!(" (−{})", fmt(b - a))
            };
            let col = if a > b {
                t.green_bright
            } else if a < b {
                t.red_bright
            } else {
                t.muted
            };
            Some((format!("{} → {}{delta}", fmt(b), fmt(a)), col))
        }
        (_, _, Some(a)) => Some((fmt(a), t.muted)),
        (_, Some(b), None) => Some((fmt(b), t.muted)),
        _ => Some(("BIN".to_string(), t.faint)),
    }
}

fn binary_notice_message(
    f: &DiffFile,
    sizes: Option<&HashMap<String, crate::github::FileByteSizes>>,
) -> String {
    let fmt = crate::github::format_byte_size;
    let sz = sizes.and_then(|m| m.get(f.path()));
    match (
        f.status.as_str(),
        sz.and_then(|s| s.before),
        sz.and_then(|s| s.after),
    ) {
        ("added", _, Some(a)) => format!("Binary file · {}", fmt(a)),
        ("deleted", Some(b), _) => format!("Binary file removed · {}", fmt(b)),
        (_, Some(b), Some(a)) => {
            let delta = if a >= b {
                format!("+{}", fmt(a - b))
            } else {
                format!("−{}", fmt(b - a))
            };
            format!("Binary file changed · {} → {} ({delta})", fmt(b), fmt(a))
        }
        (_, _, Some(a)) => format!("Binary file · {}", fmt(a)),
        (_, Some(b), None) => format!("Binary file · {}", fmt(b)),
        _ => "Binary file not shown".to_string(),
    }
}

fn render_file_tree(
    tree_len: usize,
    current: usize,
    active_tree_row: Option<usize>,
    file_tree_scroll: &UniformListScrollHandle,
    last_tree_file: &Cell<usize>,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let t = current_theme();
    let is_glass = crate::theme::current_material().is_glass();

    // Keep the active file visible in the sidebar whenever scrolling the diff changes the current file
    // (only fires on file change, so manual trackpad scrolling in the sidebar is never overridden).
    if current != last_tree_file.get() {
        last_tree_file.set(current);
        if let Some(ix) = active_tree_row {
            file_tree_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
    }

    let list_el = uniform_list(
        "diff-file-tree-scroll",
        tree_len,
        cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
            let Some(v) = this.detail.as_ref() else {
                return Vec::new();
            };
            let t = current_theme();
            let is_glass = crate::theme::current_material().is_glass();
            let pr_key = v.pr.key();
            let binary_sizes = this.binary_sizes.get(&pr_key);
            let cur_file = v.diff.current_file_index();
            let mut out = Vec::with_capacity(range.len());

            for ix in range {
                let Some(row) = v.diff.tree_rows.get(ix) else {
                    continue;
                };
                match row {
                    FileTreeRow::DirHeader(dir) => {
                        out.push(
                            div()
                                .h(px(30.0))
                                .w_full()
                                .flex()
                                .items_end()
                                .pl(if is_glass { px(16.0) } else { px(24.0) })
                                .pr_3()
                                .pb(px(4.0))
                                .text_size(px(11.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t.faint)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(dir.clone())
                                .into_any_element(),
                        );
                    }
                    FileTreeRow::File {
                        file_idx,
                        name,
                        thread_count,
                    } => {
                        let i = *file_idx;
                        let Some(f) = v.diff.files.get(i) else {
                            continue;
                        };
                        let selected = i == cur_file;
                        let sc = file_status_color(&f.status);
                        let tcount = *thread_count;
                        out.push(
                            div()
                                .id(("ftree", i))
                                .relative()
                                .w_full()
                                .cursor_pointer()
                                .h(px(30.0))
                                .when(is_glass, |s| s.px_2())
                                .child(
                                    div()
                                        .relative()
                                        .size_full()
                                        .when(is_glass, |s| s.px_2().rounded(px(8.0)))
                                        .when(!is_glass, |s| s.pl_6().pr_3())
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .when(selected && is_glass, |s| {
                                            s.shadow(t.row_selected_shadow()).child(
                                                squircle_surface(
                                                    8.0,
                                                    t.row_selected_fill(),
                                                    TRANSPARENT,
                                                    Some(t.row_top_highlight()),
                                                ),
                                            )
                                        })
                                        .when(selected && !is_glass, |s| {
                                            s.bg(t.row_selected_fill())
                                        })
                                        .when(!selected, |s| s.bg(TRANSPARENT))
                                        .when(!selected, |s| {
                                            s.hover(move |h| h.bg(t.row_hover_bg()))
                                        })
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .font_family(
                                                            crate::fonts::code_font_family(),
                                                        )
                                                        .font_weight(gpui::FontWeight::BOLD)
                                                        .text_color(sc)
                                                        .child(f.status_letter()),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_ellipsis()
                                                        .text_xs()
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(if selected {
                                                            t.text_bright
                                                        } else {
                                                            t.muted
                                                        })
                                                        .child(name.clone()),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .flex_none()
                                                .text_size(px(10.5))
                                                .font_family(crate::fonts::code_font_family())
                                                .when(tcount > 0, |s| {
                                                    s.child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(2.0))
                                                            .mr_1()
                                                            .text_size(px(10.5))
                                                            .text_color(t.muted)
                                                            .child(comment_icon(10.5, t.muted))
                                                            .child(tcount.to_string()),
                                                    )
                                                })
                                                .when(f.additions > 0, |s| {
                                                    s.child(
                                                        div()
                                                            .text_color(t.green)
                                                            .child(format!("+{}", f.additions)),
                                                    )
                                                })
                                                .when(f.deletions > 0, |s| {
                                                    s.child(
                                                        div()
                                                            .text_color(t.red)
                                                            .child(format!("−{}", f.deletions)),
                                                    )
                                                })
                                                .when_some(
                                                    binary_size_label_and_color(
                                                        f,
                                                        binary_sizes,
                                                        true,
                                                    ),
                                                    |s, (lbl, col)| {
                                                        s.child(div().text_color(col).child(lbl))
                                                    },
                                                ),
                                        ),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(v) = this.detail.as_ref() {
                                        v.diff.jump_to_file(i);
                                        cx.notify();
                                    }
                                }))
                                .into_any_element(),
                        );
                    }
                }
            }
            out
        }),
    )
    .track_scroll(file_tree_scroll)
    .flex_1()
    .min_h_0()
    .w_full();

    div()
        .id("diff-file-tree")
        .w(px(FILE_TREE_W))
        .flex_none()
        .h_full()
        .min_h_0()
        .flex()
        .flex_col()
        .overflow_hidden()
        .when(is_glass, |s| s.rounded_bl(px(12.0)))
        .bg(if is_glass { TRANSPARENT } else { t.surface })
        .border_r_1()
        .border_color(t.border)
        .child(
            div()
                .flex_none()
                .pl(if is_glass { px(16.0) } else { px(24.0) })
                .pr_3()
                .pt_2p5()
                .pb_2()
                .text_size(px(10.5))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(t.muted)
                .child("FILES"),
        )
        .child(list_el)
        .into_any_element()
}

fn render_diff_row(
    app: &SupApp,
    ix: usize,
    row: &DiffRow,
    files: &[DiffFile],
    binary_sizes: Option<&HashMap<String, crate::github::FileByteSizes>>,
    wrap: bool,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    match row {
        DiffRow::Spacer => div()
            .w_full()
            .h(px(14.0))
            .border_b_1()
            .border_color(current_theme().border)
            .into_any_element(),
        DiffRow::FileHeader {
            file_idx,
            collapsed,
            thread_count,
        } => {
            let f = &files[*file_idx];
            let path_label = if f.status == "renamed" && f.old_path != f.new_path {
                format!("{} → {}", f.old_path, f.new_path)
            } else {
                f.path().to_string()
            };
            let sc = file_status_color(&f.status);
            let fi = *file_idx;
            div()
                .id(("fhdr", ix))
                .cursor_pointer()
                .w_full()
                .h(px(32.0))
                .px_4()
                .bg(current_theme().surface)
                .border_b_1()
                .border_color(current_theme().border)
                .hover(|s| s.bg(current_theme().surface_alt))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_diff_file_collapsed(fi, cx);
                }))
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .text_xs()
                                .text_color(current_theme().muted)
                                .child(if *collapsed { "▸" } else { "▾" }),
                        )
                        .child(
                            div()
                                .px_1()
                                .bg(current_theme().chip_bg)
                                .text_size(px(10.5))
                                .font_family(crate::fonts::code_font_family())
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(sc)
                                .child(f.status_letter()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(12.0))
                                .font_family(crate::fonts::code_font_family())
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(current_theme().text_bright)
                                .child(path_label),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .flex_none()
                        .when(*thread_count > 0, |s| {
                            s.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(current_theme().muted)
                                    .child(format!(
                                        "{thread_count} {}",
                                        if *thread_count == 1 {
                                            "comment"
                                        } else {
                                            "comments"
                                        }
                                    )),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_xs()
                                .font_family(crate::fonts::code_font_family())
                                .when(f.additions > 0, |s| {
                                    s.child(
                                        div()
                                            .text_color(current_theme().green_bright)
                                            .child(format!("+{}", f.additions)),
                                    )
                                })
                                .when(f.deletions > 0, |s| {
                                    s.child(
                                        div()
                                            .text_color(current_theme().red_bright)
                                            .child(format!("−{}", f.deletions)),
                                    )
                                })
                                .when_some(
                                    binary_size_label_and_color(f, binary_sizes, false),
                                    |s, (lbl, col)| s.child(div().text_color(col).child(lbl)),
                                ),
                        ),
                )
                .into_any_element()
        }
        DiffRow::FileNotice { file_idx, message } => {
            let fi = *file_idx;
            let f = &files[fi];
            let display_msg = if f.binary && !message.starts_with("Collapsed") {
                binary_notice_message(f, binary_sizes)
            } else {
                message.clone()
            };
            div()
                .id(("fnotice", ix))
                .cursor_pointer()
                .w_full()
                .px_4()
                .py_3()
                .bg(current_theme().surface_alt)
                .border_b_1()
                .border_color(current_theme().border)
                .text_xs()
                .text_color(current_theme().muted)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_diff_file_collapsed(fi, cx);
                }))
                .child(display_msg)
                .into_any_element()
        }
        DiffRow::ImagePreview { file_idx } => {
            render_diff_image_preview(app, ix, &files[*file_idx], binary_sizes, cx)
        }
        DiffRow::HunkSep { gap, header } => {
            let mut label = String::new();
            if *gap > 0 {
                label.push_str(&format!(
                    "↕ {gap} unchanged {}",
                    if *gap == 1 { "line" } else { "lines" }
                ));
            }
            if !header.is_empty() {
                if !label.is_empty() {
                    label.push_str("   ");
                }
                label.push_str(header);
            }
            div()
                .w_full()
                .h(px(22.0))
                .px_4()
                .flex()
                .items_center()
                .bg(current_theme().sep_bg)
                .border_b_1()
                .border_color(current_theme().divider)
                .text_size(px(11.0))
                .font_family(crate::fonts::code_font_family())
                .text_color(current_theme().sep_fg)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(label)
                .into_any_element()
        }
        DiffRow::UnifiedLine {
            file_idx,
            hunk_idx,
            line_idx,
        } => {
            let f = &files[*file_idx];
            let single_side = f.status == "added" || f.status == "deleted";
            let line = &f.hunks[*hunk_idx].lines[*line_idx];
            unified_line(line, single_side, wrap)
        }
        DiffRow::SplitLine {
            file_idx,
            hunk_idx,
            left_idx,
            right_idx,
        } => {
            let h = &files[*file_idx].hunks[*hunk_idx];
            let left = left_idx.map(|i| &h.lines[i]);
            let right = right_idx.map(|i| &h.lines[i]);
            split_line(left, right, wrap)
        }
        DiffRow::ReviewThreadCard {
            thread,
            label,
            split_side,
        } => render_inline_diff_thread(app, thread, label, *split_side, cx),
    }
}

fn line_colors(kind: DiffLineKind) -> (Rgba, Option<Rgba>, Option<Rgba>, Rgba, &'static str) {
    let t = current_theme();
    match kind {
        DiffLineKind::Add => (t.add_bg, Some(t.add_emph), Some(t.add_bar), t.add_num, "+"),
        DiffLineKind::Del => (t.del_bg, Some(t.del_emph), Some(t.del_bar), t.del_num, "-"),
        DiffLineKind::Context => (t.bg, None, None, t.faint, " "),
    }
}

/// A line's text and the runs of it styled by syntax and by the word diff.
fn line_highlights(
    line: &DiffLine,
    emph_bg: Option<Rgba>,
) -> (
    gpui::SharedString,
    Vec<(std::ops::Range<usize>, HighlightStyle)>,
) {
    let text: gpui::SharedString = if line.text.is_empty() {
        gpui::SharedString::new_static(" ")
    } else {
        line.text.as_str().to_owned().into()
    };

    let len = line.text.len();
    let has_emph = emph_bg.is_some() && !line.emph.is_empty();
    let highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = if !has_emph {
        // Fast path (~90% of diff lines): syntax spans are already sorted & non-overlapping
        let mut out = Vec::with_capacity(line.spans.len());
        for s in line.spans.iter() {
            let start = s.start as usize;
            let end = s.end as usize;
            if start < end
                && end <= len
                && line.text.is_char_boundary(start)
                && line.text.is_char_boundary(end)
            {
                let mut hs = HighlightStyle {
                    color: Some(span_color(s).into()),
                    ..Default::default()
                };
                if s.bold() {
                    hs.font_weight = Some(FontWeight::BOLD);
                }
                if s.italic() {
                    hs.font_style = Some(FontStyle::Italic);
                }
                out.push((start..end, hs));
            }
        }
        out
    } else {
        // Linear two-pointer merge of sorted syntax highlights and word-diff emphasis
        let mut boundaries = smallvec::SmallVec::<[usize; 32]>::new();
        boundaries.push(0);
        boundaries.push(len);
        for s in line.spans.iter() {
            let start = s.start as usize;
            let end = s.end as usize;
            if start <= len {
                boundaries.push(start);
            }
            if end <= len {
                boundaries.push(end);
            }
        }
        for e in line.emph.iter() {
            let start = e.start as usize;
            let end = e.end as usize;
            if start <= len {
                boundaries.push(start);
            }
            if end <= len {
                boundaries.push(end);
            }
        }
        boundaries.sort_unstable();
        boundaries.dedup();

        let mut out = Vec::with_capacity(boundaries.len());
        let mut si = 0usize;
        let mut ei = 0usize;
        for pair in boundaries.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if a >= b || !line.text.is_char_boundary(a) || !line.text.is_char_boundary(b) {
                continue;
            }
            while si < line.spans.len() && (line.spans[si].end as usize) <= a {
                si += 1;
            }
            while ei < line.emph.len() && (line.emph[ei].end as usize) <= a {
                ei += 1;
            }
            let syn = line
                .spans
                .get(si)
                .filter(|s| a >= s.start as usize && b <= s.end as usize);
            let in_emph = line
                .emph
                .get(ei)
                .is_some_and(|e| a >= e.start as usize && b <= e.end as usize);
            if syn.is_some() || in_emph {
                let mut hs = HighlightStyle::default();
                if let Some(s) = syn {
                    hs.color = Some(span_color(s).into());
                    if s.bold() {
                        hs.font_weight = Some(FontWeight::BOLD);
                    }
                    if s.italic() {
                        hs.font_style = Some(FontStyle::Italic);
                    }
                }
                if in_emph {
                    hs.background_color = emph_bg.map(Into::into);
                }
                out.push((a..b, hs));
            }
        }
        out
    };

    (text, highlights)
}

fn fmt_lineno(n: u32) -> gpui::SharedString {
    if n == 0 {
        gpui::SharedString::default()
    } else {
        n.to_string().into()
    }
}

fn unified_line(line: &DiffLine, single_side: bool, wrap: bool) -> AnyElement {
    let (bg, emph_bg, _bar, num_fg, sign) = line_colors(line.kind);
    let (text, highlights) = line_highlights(line, emph_bg);
    let none = || (gpui::SharedString::default(), 0.0, 0.0, 0.0);
    let (numbers, sign_x) = if single_side {
        let no = if line.new_no > 0 {
            line.new_no
        } else {
            line.old_no
        };
        ([(fmt_lineno(no), 0.0, 46.0, 8.0), none()], 46.0)
    } else {
        (
            [
                (fmt_lineno(line.old_no), 0.0, 42.0, 6.0),
                (fmt_lineno(line.new_no), 42.0, 40.0, 8.0),
            ],
            82.0,
        )
    };
    let side = Side {
        bg,
        num_fg,
        sign,
        numbers,
        sign_x,
        code_x: sign_x + 16.0,
        pad_right: 12.0,
        text,
        highlights,
    };
    DiffLineEl::new(
        vec![Half::Line(side)],
        current_theme().divider,
        wrap,
        crate::fonts::code_font_family(),
    )
    .into_any_element()
}

fn split_half(line: Option<&DiffLine>, is_left: bool, force_context: bool) -> Half {
    let Some(l) = line else {
        return Half::Empty(current_theme().empty_bg);
    };
    let kind = if force_context {
        DiffLineKind::Context
    } else {
        l.kind
    };
    let (bg, emph_bg, _bar, num_fg, sign) = line_colors(kind);
    let no = if is_left { l.old_no } else { l.new_no };
    let (text, highlights) = line_highlights(l, emph_bg);
    Half::Line(Side {
        bg,
        num_fg,
        sign,
        numbers: [
            (fmt_lineno(no), 0.0, 46.0, 8.0),
            (gpui::SharedString::default(), 0.0, 0.0, 0.0),
        ],
        sign_x: 46.0,
        code_x: 60.0,
        pad_right: 8.0,
        text,
        highlights,
    })
}

fn split_line(left: Option<&DiffLine>, right: Option<&DiffLine>, wrap: bool) -> AnyElement {
    // If paired Del & Add lines are identical text (common in hunk rewrites), display cleanly as context
    let identical = matches!(
        (left, right),
        (Some(l), Some(r))
            if l.kind == DiffLineKind::Del && r.kind == DiffLineKind::Add && l.text == r.text
    );
    DiffLineEl::new(
        vec![
            split_half(left, true, identical),
            split_half(right, false, identical),
        ],
        current_theme().divider,
        wrap,
        crate::fonts::code_font_family(),
    )
    .into_any_element()
}

fn render_inline_diff_thread(
    app: &SupApp,
    t: &ReviewThread,
    label: &str,
    split_side: Option<bool>,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let Some(first) = t.comments.nodes.first() else {
        return div().into_any_element();
    };
    let th = current_theme();
    let key = thread_key(t);
    let pr_key = app.detail.as_ref().map(|v| v.pr.key()).unwrap_or_default();
    let ui = app.thread_ui(&pr_key, &key);
    let collapsed = ui.map_or(t.is_resolved, |ui| ui.is_collapsed(t.is_resolved));
    // Keyed by thread, so a reused list row never keeps another's click state.
    let element_id = gpui::SharedString::from(key.clone());
    let toggle = {
        let key = key.clone();
        cx.listener(move |this, _: &gpui::ClickEvent, _, cx| this.toggle_thread(&key, cx))
    };

    // A collapsed thread is one summary row
    if collapsed {
        let count = t.comments.nodes.len();
        let reply_label = if count == 1 {
            "1 comment".to_string()
        } else {
            format!("{count} comments")
        };
        return div()
            .w_full()
            .px_4()
            .py_1p5()
            .bg(th.bg)
            .border_x_1()
            .border_color(th.border)
            .child(
                div()
                    .id(element_id)
                    .cursor_pointer()
                    .on_click(toggle)
                    .w_full()
                    .h(px(28.0))
                    .px_3()
                    .bg(th.surface)
                    .border_1()
                    .border_color(th.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(th.muted)
                                    .child(login(&first.author).to_string()),
                            )
                            .child(div().text_color(th.faint).child("·"))
                            .when(t.is_resolved, |s| {
                                s.child(div().text_color(th.green_bright).child("Resolved"))
                                    .child(div().text_color(th.faint).child("·"))
                            })
                            .child(div().text_color(th.faint).child(reply_label))
                            .when(!label.is_empty(), |s| {
                                s.child(div().text_color(th.faint).child(format!("· {label}")))
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(th.faint)
                            .child(rel_time(first.created_at)),
                    ),
            )
            .into_any_element();
    }

    let side_tag = match split_side {
        Some(true) if !label.is_empty() => format!("{label} (before)"),
        Some(false) if !label.is_empty() => format!("{label} (after)"),
        _ => label.to_string(),
    };

    let mut inner = div()
        .w_full()
        .px_4()
        .py_3()
        .bg(th.surface)
        .border_y_1()
        .border_color(th.border)
        .flex()
        .flex_col()
        .gap_2p5();

    // The first comment's header holds the only Collapse control, so it is taken once.
    let mut collapse = Some(toggle);
    for (idx, c) in t.comments.nodes.iter().enumerate() {
        inner = inner.child(
            div()
                .when(idx > 0, |s| s.pt_2().border_t_1().border_color(th.divider))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(th.text_bright)
                                        .child(login(&c.author).to_string()),
                                )
                                .child(div().text_xs().text_color(th.faint).child("·"))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(th.muted)
                                        .child(rel_time(c.created_at)),
                                )
                                .when(idx == 0 && !side_tag.is_empty(), |s| {
                                    s.child(div().text_xs().text_color(th.faint).child("·"))
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .font_family(crate::fonts::code_font_family())
                                                .text_color(th.muted)
                                                .child(side_tag.clone()),
                                        )
                                }),
                        )
                        .when_some(collapse.take(), |s, toggle| {
                            s.child(
                                div()
                                    .id(element_id.clone())
                                    .cursor_pointer()
                                    .on_click(toggle)
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(th.muted)
                                    .child("Collapse")
                                    .child("▾"),
                            )
                        }),
                )
                .child({
                    let parsed = crate::markdown::parse_markdown_cached(&c.body);
                    div()
                        .max_w(px(760.0))
                        .child(crate::ui::pr_view::render_markdown_blocks(
                            app,
                            &parsed.blocks,
                            cx,
                        ))
                }),
        );
    }

    // Data cached before threads had ids can't be answered until it is refetched.
    if !t.id.is_empty() {
        inner = inner.child(render_thread_actions(app, t, &key, ui, cx));
    }

    // Full-width flush sharp-edged panel spanning both split panes (no empty left-pane hole)
    inner.into_any_element()
}

/// The full-width reply field, sent with ⌘↵, and Resolve or Unresolve.
fn render_thread_actions(
    app: &SupApp,
    t: &ReviewThread,
    key: &str,
    ui: Option<&ThreadUi>,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let th = current_theme();
    let sending = ui.is_some_and(|ui| ui.sending);
    let resolving = ui.is_some_and(|ui| ui.resolving);
    let focused = app
        .detail
        .as_ref()
        .is_some_and(|v| v.reply_focus.as_deref() == Some(key));
    let empty = TextInputState::multiline(String::new());
    let input = ui.map_or(&empty, |ui| &ui.input);
    let resolve = !t.is_resolved;
    let resolve_label = match (resolve, resolving) {
        (true, false) => "Resolve",
        (true, true) => "Resolving…",
        (false, false) => "Unresolve",
        (false, true) => "Reopening…",
    };
    // Grows with the reply up to eight rows, then scrolls.
    let height = 12.0 + 18.0 * input.rows_shown().min(8) as f32;
    let (focus_key, blur_key, resolve_key) = (key.to_string(), key.to_string(), key.to_string());

    div()
        .pt_1()
        .flex()
        .flex_row()
        .items_end()
        .gap_2()
        .child(
            div()
                .id(gpui::SharedString::from(format!("reply {key}")))
                .flex_1()
                .min_w_0()
                .h(px(height))
                .pr_3()
                .bg(th.chrome_surface())
                .border_1()
                .border_color(if focused && !sending {
                    th.accent
                } else {
                    th.border
                })
                .flex()
                .items_end()
                .gap_2()
                // Capture, so the thread has focus before the field handles the same click.
                .capture_any_mouse_down(
                    cx.listener(move |this, _, _, cx| this.focus_reply(&focus_key, cx)),
                )
                .on_mouse_down_out(
                    cx.listener(move |this, _, _, cx| this.blur_reply(&blur_key, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .when(sending, |s| s.opacity(0.5))
                        .child(text_field(
                            InputId::ThreadReply,
                            input,
                            "Reply…",
                            FieldStyle::padded(12.0, 12.0, 5.0),
                            focused && !sending,
                            cx,
                        )),
                )
                .child(
                    div()
                        .flex_none()
                        .h(px(28.0))
                        .w(px(52.0))
                        .flex()
                        .items_center()
                        .justify_end()
                        .text_size(px(11.0))
                        .text_color(th.faint)
                        .child(if sending { "Sending…" } else { "⌘↵" }),
                ),
        )
        .child(
            div()
                .id(gpui::SharedString::from(format!("resolve {key}")))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_thread_resolved(&resolve_key, resolve, cx)
                }))
                .w(px(78.0))
                .h(px(30.0))
                .flex_none()
                .bg(th.control_bg())
                .border_1()
                .border_color(th.border)
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if resolving { th.muted } else { th.text_bright })
                .child(resolve_label),
        )
        .into_any_element()
}

fn render_diff_image_preview(
    app: &SupApp,
    ix: usize,
    f: &DiffFile,
    binary_sizes: Option<&HashMap<String, crate::github::FileByteSizes>>,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let t = current_theme();
    let Some(v) = app.detail.as_ref() else {
        return div().into_any_element();
    };
    let (base_ref, head_ref) = resolve_diff_refs(&v.pr, v.detail.as_deref());
    let (before_url, after_url) =
        diff_file_image_urls(&v.pr, &base_ref, &head_ref, f, app.demo_mode);

    if before_url.is_none() && after_url.is_none() {
        return div()
            .w_full()
            .px_4()
            .py_3()
            .bg(t.surface_alt)
            .border_b_1()
            .border_color(t.border)
            .text_xs()
            .text_color(t.muted)
            .child(binary_notice_message(f, binary_sizes))
            .into_any_element();
    }

    let sizes = binary_sizes.and_then(|m| m.get(f.path()));
    let two_up = before_url.is_some() && after_url.is_some();
    let max_w = if two_up { 440.0 } else { 640.0 };
    let max_h = if two_up { 340.0 } else { 400.0 };

    let mut row = div()
        .w_full()
        .px_5()
        .py_4()
        .bg(t.surface_alt)
        .border_b_1()
        .border_color(t.border)
        .flex()
        .flex_row()
        .flex_wrap()
        .items_start()
        .gap_4();

    if let Some(url) = before_url {
        let label = if two_up { "Before" } else { "Deleted" };
        let byte_str = sizes
            .and_then(|s| s.before)
            .map(crate::github::format_byte_size);
        row = row.child(render_diff_image_card(
            app,
            ix * 2,
            &url,
            label,
            t.red_bright,
            with_alpha(t.red, if t.is_dark { 0.34 } else { 0.28 }),
            byte_str.as_deref(),
            max_w,
            max_h,
            cx,
        ));
    }

    if let Some(url) = after_url {
        let label = if two_up { "After" } else { "Added" };
        let byte_str = sizes
            .and_then(|s| s.after)
            .map(crate::github::format_byte_size);
        row = row.child(render_diff_image_card(
            app,
            ix * 2 + 1,
            &url,
            label,
            t.green_bright,
            with_alpha(t.green, if t.is_dark { 0.34 } else { 0.28 }),
            byte_str.as_deref(),
            max_w,
            max_h,
            cx,
        ));
    }

    row.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_diff_image_card(
    app: &SupApp,
    card_id: usize,
    url: &str,
    badge_label: &'static str,
    badge_fg: Rgba,
    accent_border: Rgba,
    byte_size: Option<&str>,
    max_w: f32,
    max_h: f32,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let t = current_theme();
    let stage_bg = if t.is_dark {
        with_alpha(hex(0x000000), 0.28)
    } else {
        with_alpha(hex(0x000000), 0.04)
    };
    let card_bg = if t.is_dark {
        with_alpha(hex(0xffffff), 0.03)
    } else {
        with_alpha(hex(0xffffff), 0.72)
    };
    let url_owned = url.to_string();

    match (app.image_cache.get(url), app.picture(url)) {
        (_, Some(loaded)) => {
            let nat_w = (loaded.width as f32 / loaded.scale.max(0.5)).max(1.0);
            let nat_h = (loaded.height as f32 / loaded.scale.max(0.5)).max(1.0);
            let scale = (max_w / nat_w).min(max_h / nat_h).min(1.0);
            let disp_w = (nat_w * scale).max(24.0);
            let disp_h = (nat_h * scale).max(24.0);
            let dims = format!("{} × {}", loaded.width, loaded.height);

            div()
                .id(("diff-img-card", card_id))
                .cursor_pointer()
                .rounded(px(10.0))
                .overflow_hidden()
                .bg(card_bg)
                .border_1()
                .border_color(accent_border)
                .hover(|s| s.opacity(0.96))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_gallery_at(&url_owned, cx);
                }))
                .flex()
                .flex_col()
                .child(
                    div()
                        .min_w(px(220.0))
                        .p_3()
                        .bg(stage_bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .relative()
                        .child(match loaded.render {
                            Some(render) => img(render)
                                .w(px(disp_w))
                                .h(px(disp_h))
                                .object_fit(ObjectFit::Contain)
                                .into_any_element(),
                            None => div().w(px(disp_w)).h(px(disp_h)).into_any_element(),
                        })
                        .child(app.watch_image(url)),
                )
                .child(
                    div()
                        .px_3()
                        .py_1p5()
                        .border_t_1()
                        .border_color(t.divider)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(badge_fg)
                                        .child(badge_label),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_family(crate::fonts::code_font_family())
                                        .text_color(t.muted)
                                        .child(dims),
                                )
                                .when_some(byte_size, |s, sz| {
                                    s.child(
                                        div().text_size(px(11.0)).text_color(t.faint).child("·"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .font_family(crate::fonts::code_font_family())
                                            .text_color(t.muted)
                                            .child(sz.to_string()),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(px(10.5))
                                .text_color(t.muted)
                                .child(expand_icon(10.5, t.muted))
                                .child("Expand"),
                        ),
                )
                .into_any_element()
        }
        (Some(ImageEntry::Failed(err)), _) => {
            let mut msg = format!("{badge_label}: image preview unavailable ({err})");
            if let Some(sz) = byte_size {
                msg = format!("{badge_label} · {sz} — preview unavailable ({err})");
            }
            div()
                .px_3()
                .py_2()
                .rounded(px(8.0))
                .bg(card_bg)
                .border_1()
                .border_color(t.border)
                .text_xs()
                .text_color(t.muted)
                .child(msg)
                .into_any_element()
        }
        _ => div()
            .relative()
            .child(app.watch_image(url))
            .min_w(px(220.0))
            .h(px(120.0))
            .px_4()
            .rounded(px(10.0))
            .bg(stage_bg)
            .border_1()
            .border_color(accent_border)
            .flex()
            .items_center()
            .justify_center()
            .gap_2()
            .child(spinner_icon(
                format!("diff-img-spin-{card_id}"),
                13.0,
                t.amber,
            ))
            .child(div().text_xs().text_color(t.muted).child(match byte_size {
                Some(sz) => format!("Loading {badge_label} ({sz})…"),
                None => format!("Loading {badge_label}…"),
            }))
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_thread_data_keeps_the_scroll_position() {
        let patch = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,3 @@\n one\n-two\n+2\n three\n";
        let files = Arc::new(crate::diffparse::parse_unified_diff(patch));
        let mut detail: PrDetail = serde_json::from_value(serde_json::json!({
            "reviewThreads": {"nodes": [{"path": "a.rs", "line": 1, "comments": {"nodes": [{}]}}]},
        }))
        .unwrap();
        let mut view = DiffViewState::new(Some(files), false);
        view.rebuild_rows(Some(&detail), false);
        let at = ListOffset {
            item_ix: 3,
            offset_in_item: px(7.0),
        };
        view.list_state.scroll_to(at);
        detail.review_threads.nodes[0].is_resolved = true;
        view.refresh_rows(Some(&detail));
        let top = view.list_state.logical_scroll_top();
        assert_eq!((top.item_ix, top.offset_in_item), (3, px(7.0)));
    }
}
