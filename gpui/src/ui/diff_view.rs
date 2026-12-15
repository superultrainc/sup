//! Virtualized syntax-highlighted diff view (unified & side-by-side split) with file tree sidebar
//! and inline review threads, styled in Cinder Peak.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, FontStyle, FontWeight, HighlightStyle, InteractiveElement, IntoElement,
    ListAlignment, ListOffset, ListState, ParentElement, Rgba, Styled, StyledText, Window, div,
    list, prelude::*, px,
};

use crate::diffparse::{DiffFile, DiffLine, DiffLineKind};
use crate::model::{PrDetail, ReviewThread, login};
use crate::theme::current_theme;
use crate::ui::SupApp;
use crate::ui::pr_view::rel_time;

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
    pub list_state: ListState,
    pub last_split: bool,
}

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
            list_state: ListState::new(0, ListAlignment::Top, px(360.0)),
            last_split: false,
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
        self.last_split = split;
        let mut rows = Vec::new();
        let mut file_marks = Vec::new();
        let mut thread_marks = Vec::new();

        let all_threads: &[ReviewThread] = detail
            .map(|d| d.review_threads.nodes.as_slice())
            .unwrap_or(&[]);

        for (fi, f) in self.files.iter().enumerate() {
            if fi > 0 {
                rows.push(DiffRow::Spacer);
            }
            file_marks.push(rows.len());

            let file_threads: Vec<&ReviewThread> = all_threads
                .iter()
                .filter(|t| {
                    !t.comments.nodes.is_empty()
                        && (t.path == f.path() || (!f.old_path.is_empty() && t.path == f.old_path))
                })
                .collect();
            let collapsed = self.is_file_collapsed(f);

            rows.push(DiffRow::FileHeader {
                file_idx: fi,
                collapsed,
                thread_count: file_threads.len(),
            });

            if f.binary {
                rows.push(DiffRow::FileNotice {
                    file_idx: fi,
                    message: "Binary file not shown".to_string(),
                });
                continue;
            }
            if f.hunks.is_empty() {
                rows.push(DiffRow::FileNotice {
                    file_idx: fi,
                    message: "No content changes".to_string(),
                });
                continue;
            }
            if collapsed {
                let why = if f.is_generated() {
                    "generated file"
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
            let mut place_anchor = |left: bool, line_no: usize, rows: &mut Vec<DiffRow>, tmarks: &mut Vec<usize>| {
                if line_no == 0 || !placed.insert((left, line_no)) {
                    return;
                }
                if let Some(ts) = by_line.get(&(left, line_no)) {
                    for t in ts {
                        tmarks.push(rows.len());
                        rows.push(DiffRow::ReviewThreadCard {
                            thread: (*t).clone(),
                            label: String::new(),
                            split_side: None,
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

        self.rows = rows;
        self.file_marks = file_marks;
        self.thread_marks = thread_marks;
        self.list_state.reset(self.rows.len());
    }

    pub fn current_file_index(&self) -> usize {
        let top = self.list_state.logical_scroll_top().item_ix;
        let mut cur = 0;
        for (i, &mk) in self.file_marks.iter().enumerate() {
            if mk <= top + 1 {
                cur = i;
            }
        }
        cur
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
    let main_w = if show_tree { win_w - 260.0 } else { win_w };
    let want_split = view.diff.is_split(main_w);
    if view.diff.rows.is_empty() || view.diff.last_split != want_split {
        let detail_ref = view.detail.clone();
        view.diff.rebuild_rows(detail_ref.as_ref(), want_split);
    }

    let layout = view.diff.layout;
    let wrap = view.diff.wrap;
    let file_count = view.diff.files.len();
    let total_adds: usize = view.diff.files.iter().map(|f| f.additions).sum();
    let total_dels: usize = view.diff.files.iter().map(|f| f.deletions).sum();
    let cur_file = view.diff.current_file_index();
    let list_state = view.diff.list_state.clone();
    let files_arc = view.diff.files.clone();
    let detail_clone = view.detail.clone();

    let toolbar = render_diff_toolbar(
        file_count,
        total_adds,
        total_dels,
        layout,
        wrap,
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
            render_diff_row(ix, row, files, wrap, cx)
        }),
    )
    .size_full();

    let main_diff = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(current_theme().bg)
        .px_4()
        .py_3()
        .child(list_el);

    let body = if show_tree {
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_row()
            .child(render_file_tree(
                &files_arc,
                cur_file,
                detail_clone.as_ref(),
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
    file_count: usize,
    adds: usize,
    dels: usize,
    layout: DiffLayout,
    wrap: bool,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let t = current_theme();
    let seg_btn = |id: &'static str, label: &'static str, active: bool| {
        div()
            .id(id)
            .cursor_pointer()
            .px_2()
            .py_0p5()
            .rounded_sm()
            .when(active, |s| s.bg(t.surface_alt))
            .text_xs()
            .font_weight(if active {
                gpui::FontWeight::SEMIBOLD
            } else {
                gpui::FontWeight::MEDIUM
            })
            .text_color(if active { t.text_bright } else { t.muted })
            .hover(move |s| s.text_color(t.text_bright).bg(t.surface_alt))
            .child(label)
    };

    div()
        .w_full()
        .h(px(36.0))
        .px_5()
        .bg(current_theme().bg)
        .border_b_1()
        .border_color(current_theme().border)
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(current_theme().text_secondary)
                        .child(format!(
                            "{file_count} {}",
                            if file_count == 1 {
                                "file changed"
                            } else {
                                "files changed"
                            }
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_xs()
                        .font_family("Menlo")
                        .child(div().text_color(current_theme().green_bright).child(format!("+{adds}")))
                        .child(div().text_color(current_theme().red_bright).child(format!("-{dels}"))),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    seg_btn("diff-auto", "Auto", layout == DiffLayout::Auto).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.set_diff_layout(DiffLayout::Auto, cx);
                        }),
                    ),
                )
                .child(
                    seg_btn("diff-split", "Split", layout == DiffLayout::Split).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.set_diff_layout(DiffLayout::Split, cx);
                        }),
                    ),
                )
                .child(
                    seg_btn("diff-unified", "Unified", layout == DiffLayout::Unified).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.set_diff_layout(DiffLayout::Unified, cx);
                        }),
                    ),
                )
                .child(div().w(px(1.0)).h(px(12.0)).mx_1p5().bg(t.border))
                .child(
                    div()
                        .id("diff-wrap-btn")
                        .cursor_pointer()
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .text_xs()
                        .font_weight(if wrap {
                            gpui::FontWeight::SEMIBOLD
                        } else {
                            gpui::FontWeight::MEDIUM
                        })
                        .text_color(if wrap { t.text_secondary } else { t.muted })
                        .hover(move |s| s.text_color(t.text_bright).bg(t.surface_alt))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_diff_wrap(cx);
                        }))
                        .child(if wrap { "✓ Wrap" } else { "Wrap" }),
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

fn render_file_tree(
    files: &[DiffFile],
    current: usize,
    detail: Option<&PrDetail>,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let mut threads_by_path: HashMap<&str, usize> = HashMap::new();
    if let Some(d) = detail {
        for t in &d.review_threads.nodes {
            if !t.comments.nodes.is_empty() {
                *threads_by_path.entry(t.path.as_str()).or_default() += 1;
            }
        }
    }

    let mut list_col = div().flex().flex_col().gap_0p5().w_full();
    let mut prev_dir = String::new();

    for (i, f) in files.iter().enumerate() {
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
            list_col = list_col.child(
                div()
                    .px_3()
                    .pt_2()
                    .pb_0p5()
                    .text_size(px(11.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(current_theme().faint)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(dir.clone()),
            );
        }
        prev_dir = dir.clone();

        let selected = i == current;
        let sc = file_status_color(&f.status);
        let tcount = threads_by_path.get(f.path()).copied().unwrap_or(0);

        list_col = list_col.child(
            div()
                .id(("ftree", i))
                .relative()
                .cursor_pointer()
                .h(px(30.0))
                .pl(if dir.is_empty() { px(12.0) } else { px(20.0) })
                .pr_3()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .bg(if selected {
                    current_theme().row_selected
                } else {
                    current_theme().surface
                })
                .when(selected, |s| {
                    s.child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0p5()
                            .bottom_0p5()
                            .w(px(3.0))
                            .rounded_r_sm()
                            .bg(current_theme().accent),
                    )
                })
                .when(!selected, |s| s.hover(|h| h.bg(current_theme().surface_hover)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(v) = this.detail.as_ref() {
                        v.diff.jump_to_file(i);
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_family("Menlo")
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
                                .font_weight(if selected {
                                    gpui::FontWeight::SEMIBOLD
                                } else {
                                    gpui::FontWeight::NORMAL
                                })
                                .text_color(if selected {
                                    current_theme().text_bright
                                } else {
                                    current_theme().text_secondary
                                })
                                .child(name),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .flex_none()
                        .text_size(px(10.5))
                        .font_family("Menlo")
                        .when(tcount > 0, |s| {
                            s.child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(current_theme().amber)
                                    .mr_0p5(),
                            )
                        })
                        .when(f.additions > 0, |s| {
                            s.child(
                                div()
                                    .text_color(current_theme().green)
                                    .child(format!("+{}", f.additions)),
                            )
                        })
                        .when(f.deletions > 0, |s| {
                            s.child(
                                div()
                                    .text_color(current_theme().red)
                                    .child(format!("-{}", f.deletions)),
                            )
                        }),
                ),
        );
    }

    div()
        .id("diff-file-tree")
        .w(px(260.0))
        .flex_none()
        .h_full()
        .overflow_y_scroll()
        .bg(current_theme().surface)
        .border_r_1()
        .border_color(current_theme().border)
        .py_2()
        .child(
            div()
                .px_3()
                .pb_2()
                .text_size(px(11.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(current_theme().muted)
                .child(format!("FILES ({})", files.len())),
        )
        .child(list_col)
        .into_any_element()
}

fn render_diff_row(
    ix: usize,
    row: &DiffRow,
    files: &[DiffFile],
    wrap: bool,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    match row {
        DiffRow::Spacer => div().h(px(14.0)).into_any_element(),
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
                .px_3()
                .py_2()
                .rounded_t_md()
                .when(*collapsed, |s| s.rounded_b_md())
                .bg(current_theme().surface)
                .border_1()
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
                                .px_1p5()
                                .py_0p5()
                                .rounded_xs()
                                .bg(current_theme().chip_bg)
                                .text_size(px(10.5))
                                .font_family("Menlo")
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
                                .text_size(px(12.5))
                                .font_family("Menlo")
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(current_theme().text_bright)
                                .child(path_label),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .flex_none()
                        .when(*thread_count > 0, |s| {
                            s.child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(current_theme().amber_bg)
                                    .text_size(px(10.5))
                                    .text_color(current_theme().amber)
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
                                .font_family("Menlo")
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
                                            .child(format!("-{}", f.deletions)),
                                    )
                                }),
                        ),
                )
                .into_any_element()
        }
        DiffRow::FileNotice { file_idx, message } => {
            let fi = *file_idx;
            div()
                .id(("fnotice", ix))
                .cursor_pointer()
                .w_full()
                .px_4()
                .py_3()
                .bg(current_theme().surface_alt)
                .border_x_1()
                .border_b_1()
                .border_color(current_theme().border)
                .rounded_b_md()
                .text_xs()
                .text_color(current_theme().muted)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_diff_file_collapsed(fi, cx);
                }))
                .child(message.clone())
                .into_any_element()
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
                .px_3()
                .py_1()
                .bg(current_theme().sep_bg)
                .border_x_1()
                .border_y_1()
                .border_color(current_theme().divider)
                .text_size(px(11.5))
                .font_family("Menlo")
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
            render_unified_line(line, single_side, wrap)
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
            render_split_line(left, right, wrap)
        }
        DiffRow::ReviewThreadCard {
            thread,
            label,
            split_side,
        } => render_inline_diff_thread(thread, label, *split_side),
    }
}

fn line_colors(kind: DiffLineKind) -> (Rgba, Option<Rgba>, Option<Rgba>, Rgba, &'static str) {
    match kind {
        DiffLineKind::Add => (
            current_theme().add_bg,
            Some(current_theme().add_emph),
            Some(current_theme().add_bar),
            current_theme().add_num,
            "+",
        ),
        DiffLineKind::Del => (
            current_theme().del_bg,
            Some(current_theme().del_emph),
            Some(current_theme().del_bar),
            current_theme().del_num,
            "-",
        ),
        DiffLineKind::Context => (current_theme().bg, None, None, current_theme().faint, " "),
    }
}

fn render_code_styled(line: &DiffLine, emph_bg: Option<Rgba>, wrap: bool) -> AnyElement {
    let text = if line.text.is_empty() {
        " ".to_string()
    } else {
        line.text.clone()
    };

    // Merge syntax highlights and word-diff emphasis into sorted, non-overlapping StyledText ranges
    let len = line.text.len();
    let mut boundaries: Vec<usize> = vec![0, len];
    for s in &line.spans {
        if s.start <= len {
            boundaries.push(s.start);
        }
        if s.end <= len {
            boundaries.push(s.end);
        }
    }
    if emph_bg.is_some() {
        for e in &line.emph {
            if e.start <= len {
                boundaries.push(e.start);
            }
            if e.end <= len {
                boundaries.push(e.end);
            }
        }
    }
    boundaries.sort_unstable();
    boundaries.dedup();

    let mut highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    for pair in boundaries.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if a >= b || !line.text.is_char_boundary(a) || !line.text.is_char_boundary(b) {
            continue;
        }
        let syn = line.spans.iter().find(|s| a >= s.start && b <= s.end);
        let in_emph = emph_bg.is_some() && line.emph.iter().any(|e| a >= e.start && b <= e.end);
        if syn.is_some() || in_emph {
            let mut hs = HighlightStyle::default();
            if let Some(s) = syn {
                hs.color = Some(s.fg.into());
                if s.bold {
                    hs.font_weight = Some(FontWeight::BOLD);
                }
                if s.italic {
                    hs.font_style = Some(FontStyle::Italic);
                }
            }
            if in_emph {
                hs.background_color = emph_bg.map(Into::into);
            }
            highlights.push((a..b, hs));
        }
    }

    let styled = if highlights.is_empty() {
        StyledText::new(text)
    } else {
        StyledText::new(text).with_highlights(highlights)
    };

    let mut el = div()
        .flex_1()
        .min_w_0()
        .text_size(px(12.0))
        .line_height(px(19.0))
        .font_family("Menlo")
        .text_color(current_theme().text);

    if !wrap {
        el = el.overflow_hidden().whitespace_nowrap().text_ellipsis();
    }

    el.child(styled).into_any_element()
}

fn fmt_lineno(n: usize) -> String {
    if n == 0 {
        String::new()
    } else {
        n.to_string()
    }
}

fn render_unified_line(line: &DiffLine, single_side: bool, wrap: bool) -> AnyElement {
    let (bg, emph_bg, bar, num_fg, sign) = line_colors(line.kind);
    let mut row = div()
        .relative()
        .w_full()
        .min_h(px(21.0))
        .bg(bg)
        .border_x_1()
        .border_color(current_theme().border)
        .flex()
        .flex_row()
        .items_start()
        .when_some(bar, |s, c| {
            s.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(3.0))
                    .bg(c),
            )
        });

    if single_side {
        let no = if line.new_no > 0 {
            line.new_no
        } else {
            line.old_no
        };
        row = row.child(
            div()
                .w(px(46.0))
                .pl_2()
                .pr_2()
                .flex_none()
                .flex()
                .justify_end()
                .text_size(px(11.0))
                .line_height(px(19.0))
                .font_family("Menlo")
                .text_color(num_fg)
                .child(fmt_lineno(no)),
        );
    } else {
        row = row
            .child(
                div()
                    .w(px(42.0))
                    .pl_2()
                    .pr_1p5()
                    .flex_none()
                    .flex()
                    .justify_end()
                    .text_size(px(11.0))
                    .line_height(px(19.0))
                    .font_family("Menlo")
                    .text_color(num_fg)
                    .child(fmt_lineno(line.old_no)),
            )
            .child(
                div()
                    .w(px(40.0))
                    .pr_2()
                    .flex_none()
                    .flex()
                    .justify_end()
                    .text_size(px(11.0))
                    .line_height(px(19.0))
                    .font_family("Menlo")
                    .text_color(num_fg)
                    .child(fmt_lineno(line.new_no)),
            );
    }

    row.child(
        div()
            .w(px(16.0))
            .flex_none()
            .text_size(px(12.0))
            .line_height(px(19.0))
            .font_family("Menlo")
            .text_color(num_fg)
            .child(sign),
    )
    .child(
        div()
            .flex_1()
            .min_w_0()
            .pr_3()
            .child(render_code_styled(line, emph_bg, wrap)),
    )
    .into_any_element()
}

fn render_split_side(
    line: Option<&DiffLine>,
    is_left: bool,
    force_context: bool,
    wrap: bool,
) -> AnyElement {
    let Some(l) = line else {
        return div()
            .flex_1()
            .min_w_0()
            .min_h(px(21.0))
            .bg(current_theme().empty_bg)
            .into_any_element();
    };
    let kind = if force_context {
        DiffLineKind::Context
    } else {
        l.kind
    };
    let (bg, emph_bg, bar, num_fg, sign) = line_colors(kind);
    let no = if is_left { l.old_no } else { l.new_no };

    div()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h(px(21.0))
        .bg(bg)
        .flex()
        .flex_row()
        .items_start()
        .when_some(bar, |s, c| {
            s.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(3.0))
                    .bg(c),
            )
        })
        .child(
            div()
                .w(px(46.0))
                .pl_2()
                .pr_2()
                .flex_none()
                .flex()
                .justify_end()
                .text_size(px(11.0))
                .line_height(px(19.0))
                .font_family("Menlo")
                .text_color(num_fg)
                .child(fmt_lineno(no)),
        )
        .child(
            div()
                .w(px(14.0))
                .flex_none()
                .text_size(px(12.0))
                .line_height(px(19.0))
                .font_family("Menlo")
                .text_color(num_fg)
                .child(sign),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pr_2()
                .child(render_code_styled(l, emph_bg, wrap)),
        )
        .into_any_element()
}

fn render_split_line(left: Option<&DiffLine>, right: Option<&DiffLine>, wrap: bool) -> AnyElement {
    // If paired Del & Add lines are identical text (common in hunk rewrites), display cleanly as context
    let identical = matches!(
        (left, right),
        (Some(l), Some(r))
            if l.kind == DiffLineKind::Del && r.kind == DiffLineKind::Add && l.text == r.text
    );
    div()
        .w_full()
        .border_x_1()
        .border_color(current_theme().border)
        .flex()
        .flex_row()
        .items_stretch()
        .child(render_split_side(left, true, identical, wrap))
        .child(div().w(px(1.0)).flex_none().bg(current_theme().divider))
        .child(render_split_side(right, false, identical, wrap))
        .into_any_element()
}

fn render_inline_diff_thread(
    t: &ReviewThread,
    label: &str,
    split_side: Option<bool>,
) -> AnyElement {
    let Some(first) = t.comments.nodes.first() else {
        return div().into_any_element();
    };
    let th = current_theme();

    // Collapse resolved inline review threads to a compact single summary row
    if t.is_resolved {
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
                    .w_full()
                    .h(px(28.0))
                    .px_3()
                    .rounded_md()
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
                            .child(div().text_color(th.green_bright).child("Resolved"))
                            .child(div().text_color(th.faint).child("·"))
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

    let border_col = th.amber;

    let mut inner = div()
        .w_full()
        .relative()
        .rounded_md()
        .bg(current_theme().surface)
        .border_1()
        .border_color(current_theme().border_strong)
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(3.0))
                .bg(border_col),
        )
        .child(
            div()
                .pl_4()
                .pr_3()
                .py_1p5()
                .bg(current_theme().surface_alt)
                .border_b_1()
                .border_color(current_theme().divider)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(current_theme().text_bright)
                                .child(login(&first.author).to_string()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(current_theme().muted)
                                .child(format!("commented {}", rel_time(first.created_at))),
                        )
                        .when(!label.is_empty(), |s| {
                            s.child(
                                div()
                                    .text_xs()
                                    .text_color(current_theme().faint)
                                    .child(format!("· {label}")),
                            )
                        }),
                )
                .when(t.is_resolved, |s| {
                    s.child(
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .bg(current_theme().add_bg)
                            .text_size(px(10.5))
                            .text_color(current_theme().green_bright)
                            .child("Resolved"),
                    )
                }),
        );

    for (idx, c) in t.comments.nodes.iter().enumerate() {
        inner = inner.child(
            div()
                .pl_4()
                .pr_3()
                .py_2()
                .when(idx > 0, |s| s.border_t_1().border_color(current_theme().divider))
                .flex()
                .flex_col()
                .gap_1()
                .when(idx > 0, |s| {
                    s.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(current_theme().text_bright)
                                    .child(login(&c.author).to_string()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(current_theme().muted)
                                    .child(rel_time(c.created_at)),
                            ),
                    )
                })
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(19.0))
                        .text_color(current_theme().text)
                        .child(c.body.trim().to_string()),
                ),
        );
    }

    match split_side {
        Some(true) => div()
            .w_full()
            .border_x_1()
            .border_color(th.border)
            .flex()
            .flex_row()
            .items_stretch()
            .child(div().flex_1().min_w_0().p_3().bg(th.bg).child(inner))
            .child(div().w(px(1.0)).flex_none().bg(th.divider))
            .child(div().flex_1().min_w_0().bg(th.empty_bg))
            .into_any_element(),
        Some(false) => div()
            .w_full()
            .border_x_1()
            .border_color(th.border)
            .flex()
            .flex_row()
            .items_stretch()
            .child(div().flex_1().min_w_0().bg(th.empty_bg))
            .child(div().w(px(1.0)).flex_none().bg(th.divider))
            .child(div().flex_1().min_w_0().p_3().bg(th.bg).child(inner))
            .into_any_element(),
        None => div()
            .w_full()
            .px_4()
            .py_2()
            .bg(th.bg)
            .border_x_1()
            .border_color(th.border)
            .child(inner)
            .into_any_element(),
    }
}
