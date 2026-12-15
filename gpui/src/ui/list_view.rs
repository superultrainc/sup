//! PR list view: Cinder Peak typography-first desktop UI with virtualized `uniform_list`.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString, Styled,
    Window, div, prelude::*, px, uniform_list,
};

use crate::model::{PR, StatusKind, get_reviewer};
use crate::sort::SortColumn;
use crate::theme::DARK;
use crate::ui::SupApp;

pub fn render_list_screen(
    app: &mut SupApp,
    window: &mut Window,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let win_w = window.viewport_size().width.as_f32();
    let show_branch = win_w >= 1140.0;
    let show_reviewer = win_w >= 940.0;
    let show_author = win_w >= 800.0;

    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(DARK.bg)
        .text_color(DARK.text)
        .child(render_top_bar(app, cx))
        .child(render_table_header(
            app,
            show_author,
            show_reviewer,
            show_branch,
            cx,
        ))
        .child(render_table_body(
            app,
            show_author,
            show_reviewer,
            show_branch,
            cx,
        ))
        .child(render_footer(app, cx))
        .into_any_element()
}

fn keycap(label: &'static str) -> impl IntoElement {
    div()
        .px_1()
        .py_0p5()
        .rounded_xs()
        .bg(DARK.chip_bg)
        .border_1()
        .border_color(DARK.border)
        .text_size(px(10.0))
        .line_height(px(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(DARK.muted)
        .child(label)
}

fn render_top_bar(app: &SupApp, cx: &mut Context<SupApp>) -> AnyElement {
    let org_label = if app.demo_mode {
        "acme-corp".to_string()
    } else if app.mine_mode {
        format!("@{}", app.current_user)
    } else if !app.orgs.is_empty() {
        app.orgs.join(", ")
    } else {
        "github".to_string()
    };

    let active_filters = app.filter.active_labels();
    let my_prs_on = !app.current_user.is_empty()
        && app.filter.author_filter == format!("!{}", app.current_user);
    let my_rev_on = !app.current_user.is_empty()
        && app.filter.author_filter == format!("@{}", app.current_user);

    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .flex_1()
        .min_w_0()
        // Brand wordmark
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .flex_none()
                .child(div().w(px(8.0)).h(px(8.0)).rounded_full().bg(DARK.accent))
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(DARK.text_bright)
                        .child("sup"),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(DARK.muted)
                        .child(org_label),
                )
                .when(app.demo_mode, |s| {
                    s.child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_full()
                            .bg(DARK.accent_bg)
                            .text_size(px(10.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(DARK.accent)
                            .child("DEMO"),
                    )
                }),
        );

    if app.filter_mode {
        let query_text = if app.filter.filter_text.is_empty() {
            div()
                .flex()
                .items_center()
                .child(div().w(px(2.0)).h(px(15.0)).rounded_xs().bg(DARK.accent))
                .child(
                    div()
                        .ml_1p5()
                        .text_size(px(13.0))
                        .text_color(DARK.faint)
                        .child("Filter by title, #repo, @reviewer, !author, or status…"),
                )
        } else {
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(DARK.text_bright)
                        .child(app.filter.filter_text.clone()),
                )
                .child(
                    div()
                        .ml_0p5()
                        .w(px(2.0))
                        .h(px(15.0))
                        .rounded_xs()
                        .bg(DARK.accent),
                )
        };

        left = left.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .flex_1()
                .max_w(px(480.0))
                .h(px(30.0))
                .px_3()
                .rounded_md()
                .bg(DARK.bg)
                .border_1()
                .border_color(DARK.accent)
                .gap_2()
                .child(query_text)
                .child(keycap("esc")),
        );
    } else if !active_filters.is_empty() {
        let mut chips = div().flex().items_center().gap_1p5().flex_wrap();
        for label in active_filters {
            chips = chips.child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .bg(DARK.accent_bg)
                    .border_1()
                    .border_color(DARK.accent)
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(DARK.text_bright)
                    .child(label),
            );
        }
        chips = chips.child(
            div()
                .id("clear-filters")
                .cursor_pointer()
                .px_2()
                .py_0p5()
                .rounded_full()
                .text_xs()
                .text_color(DARK.muted)
                .hover(|s| s.text_color(DARK.text_bright).bg(DARK.surface_alt))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.clear_all_filters(cx);
                }))
                .child("Clear"),
        );
        left = left.child(chips);
    } else {
        left = left.child(
            div()
                .id("open-filter-btn")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .w(px(300.0))
                .h(px(30.0))
                .px_3()
                .rounded_md()
                .bg(DARK.bg)
                .border_1()
                .border_color(DARK.border)
                .hover(|s| s.border_color(DARK.border_strong))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.filter_mode = true;
                    cx.notify();
                }))
                .child(
                    div()
                        .text_xs()
                        .text_color(DARK.faint)
                        .child("Filter pull requests…"),
                )
                .child(keycap("/")),
        );
    }

    let filter_btn = |id: &'static str, label: &'static str, shortcut: &'static str, active: bool| {
        let (bg, border, fg) = if active {
            (DARK.accent_bg, DARK.accent, DARK.text_bright)
        } else {
            (DARK.surface_alt, DARK.border, DARK.text_secondary)
        };
        div()
            .id(id)
            .cursor_pointer()
            .h(px(28.0))
            .px_2p5()
            .rounded_md()
            .bg(bg)
            .border_1()
            .border_color(border)
            .flex()
            .items_center()
            .gap_1p5()
            .text_xs()
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(fg)
            .hover(|s| s.text_color(DARK.text_bright).border_color(DARK.border_strong))
            .child(label)
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(if active { DARK.accent } else { DARK.faint })
                    .child(shortcut),
            )
    };

    let right = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_1p5()
        .flex_none()
        .child(
            filter_btn("btn-my-prs", "My PRs", "a", my_prs_on).on_click(cx.listener(
                |this, _, _, cx| {
                    this.toggle_my_prs(cx);
                },
            )),
        )
        .child(
            filter_btn("btn-my-reviews", "Reviews", "r", my_rev_on).on_click(cx.listener(
                |this, _, _, cx| {
                    this.toggle_my_reviews(cx);
                },
            )),
        )
        .child(
            filter_btn(
                "btn-status",
                "Status",
                "s",
                app.filter.status_filter_index.is_some(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.cycle_status_filter(1, cx);
            })),
        )
        .child(
            filter_btn(
                "btn-repo",
                "Repo",
                "p",
                app.filter.repo_filter_index.is_some(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.cycle_repo_filter(1, cx);
            })),
        )
        .child(
            filter_btn("btn-palette", "Commands", "⌘K", app.palette.is_some()).on_click(
                cx.listener(|this, _, _, cx| {
                    this.open_palette(cx);
                }),
            ),
        )
        .child(
            filter_btn("btn-refresh", "Refresh", "R", app.refreshing).on_click(cx.listener(
                |this, _, _, cx| {
                    this.start_refresh(cx);
                },
            )),
        )
        .child(
            div()
                .id("btn-help")
                .cursor_pointer()
                .w(px(28.0))
                .h(px(28.0))
                .rounded_md()
                .bg(if app.help_mode {
                    DARK.accent_bg
                } else {
                    DARK.surface_alt
                })
                .border_1()
                .border_color(if app.help_mode {
                    DARK.accent
                } else {
                    DARK.border
                })
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(if app.help_mode {
                    DARK.accent
                } else {
                    DARK.muted
                })
                .hover(|s| s.text_color(DARK.text_bright).border_color(DARK.border_strong))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.help_mode = !this.help_mode;
                    cx.notify();
                }))
                .child("?"),
        );

    div()
        .w_full()
        .h(px(50.0))
        .px_4()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .bg(DARK.surface)
        .border_b_1()
        .border_color(DARK.border)
        .child(left)
        .child(right)
        .into_any_element()
}

fn render_table_header(
    app: &SupApp,
    show_author: bool,
    show_reviewer: bool,
    show_branch: bool,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let sort = app.sort;

    let hdr_btn =
        |col: SortColumn, width: Option<f32>, align_right: bool, cx: &mut Context<SupApp>| {
            let active = sort.by == col;
            let label = sort.header_label(col.header());
            let mut el = div()
                .id(SharedString::from(format!("hdr-{}", col.name())))
                .cursor_pointer()
                .flex()
                .items_center()
                .text_size(px(11.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(if active { DARK.accent } else { DARK.faint })
                .hover(|s| s.text_color(DARK.text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_sort(col, cx);
                }))
                .child(label);
            if align_right {
                el = el.justify_end();
            }
            if let Some(w) = width {
                el = el.w(px(w)).flex_none();
            } else {
                el = el.flex_1().min_w(px(200.0));
            }
            el
        };

    let mut row = div()
        .w_full()
        .h(px(30.0))
        .px_4()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .bg(DARK.bg)
        .border_b_1()
        .border_color(DARK.border)
        .child(hdr_btn(SortColumn::Status, Some(106.0), false, cx))
        .child(hdr_btn(SortColumn::Repo, Some(124.0), false, cx))
        .child(hdr_btn(SortColumn::Number, Some(56.0), true, cx))
        .child(hdr_btn(SortColumn::Title, None, false, cx));

    if show_author {
        row = row.child(hdr_btn(SortColumn::Author, Some(84.0), false, cx));
    }
    if show_reviewer {
        row = row.child(hdr_btn(SortColumn::Reviewer, Some(88.0), false, cx));
    }
    if show_branch {
        row = row.child(hdr_btn(SortColumn::Branch, Some(176.0), false, cx));
    }
    row = row.child(hdr_btn(SortColumn::Size, Some(98.0), true, cx));

    row.into_any_element()
}

fn render_table_body(
    app: &mut SupApp,
    show_author: bool,
    show_reviewer: bool,
    show_branch: bool,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    if let Some(err) = &app.error {
        return div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(DARK.red)
                    .child(format!("Could not load pull requests: {err}")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(DARK.muted)
                    .child("Press R to retry or q to quit."),
            )
            .into_any_element();
    }

    if app.loading && app.filtered.is_empty() {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_sm()
                    .text_color(DARK.amber)
                    .child("Loading pull requests…"),
            )
            .into_any_element();
    }

    if app.filtered.is_empty() {
        return div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(DARK.text_secondary)
                    .child("No pull requests match the current filter"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(DARK.muted)
                    .child("Press Esc to clear filters"),
            )
            .into_any_element();
    }

    let count = app.filtered.len();
    let scroll_handle = app.list_scroll_handle.clone();

    div()
        .flex_1()
        .w_full()
        .overflow_hidden()
        .child(
            uniform_list(
                "pr-list",
                count,
                cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                    let mut items = Vec::with_capacity(range.len());
                    for ix in range {
                        if let Some(pr) = this.filtered.get(ix) {
                            let selected = this.cursor == ix;
                            let kind = this.row_kind(pr);
                            items.push(render_pr_row(
                                ix,
                                pr,
                                kind,
                                selected,
                                show_author,
                                show_reviewer,
                                show_branch,
                                cx,
                            ));
                        }
                    }
                    items
                }),
            )
            .track_scroll(&scroll_handle)
            .size_full(),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_pr_row(
    ix: usize,
    pr: &PR,
    kind: StatusKind,
    selected: bool,
    show_author: bool,
    show_reviewer: bool,
    show_branch: bool,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let (badge_fg, badge_bg, badge_border) = DARK.status_colors(kind);
    let reviewer = get_reviewer(pr).to_string();
    let is_draft = pr.is_draft;

    let title_color = if selected {
        DARK.text_bright
    } else if is_draft {
        DARK.muted
    } else {
        DARK.text
    };

    let mut row = div()
        .id(ix)
        .relative()
        .w_full()
        .h(px(38.0))
        .px_4()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .cursor_pointer()
        .border_b_1()
        .border_color(DARK.divider)
        .bg(if selected { DARK.row_selected } else { DARK.bg })
        .when(selected, |s| {
            s.child(
                div()
                    .absolute()
                    .left_0()
                    .top_1()
                    .bottom_1()
                    .w(px(3.0))
                    .rounded_r_sm()
                    .bg(DARK.accent),
            )
        })
        .when(!selected, |s| s.hover(|h| h.bg(DARK.surface_hover)))
        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _window, cx| {
            let was_selected = this.cursor == ix;
            this.select_row(ix, cx);
            if was_selected || event.click_count() >= 2 {
                this.open_selected_pr(false, cx);
            }
        }))
        // Clean rounded status pill with status dot — no brackets
        .child(
            div().w(px(106.0)).flex_none().flex().items_center().child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .bg(badge_bg)
                    .border_1()
                    .border_color(badge_border)
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(badge_fg))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .line_height(px(15.0))
                            .font_weight(if selected {
                                gpui::FontWeight::SEMIBOLD
                            } else {
                                gpui::FontWeight::MEDIUM
                            })
                            .text_color(badge_fg)
                            .child(kind.label()),
                    ),
            ),
        )
        // Repository
        .child(
            div()
                .w(px(124.0))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if selected {
                    DARK.text
                } else {
                    DARK.muted
                })
                .child(pr.repository.name.clone()),
        )
        // PR number (directly left of title)
        .child(
            div()
                .w(px(56.0))
                .flex_none()
                .flex()
                .justify_end()
                .text_size(px(12.0))
                .font_family("Menlo")
                .font_weight(if selected {
                    gpui::FontWeight::MEDIUM
                } else {
                    gpui::FontWeight::NORMAL
                })
                .text_color(if selected {
                    DARK.text_secondary
                } else {
                    DARK.faint
                })
                .child(format!("#{}", pr.number)),
        )
        // Title (primary typographic anchor)
        .child(
            div()
                .flex_1()
                .min_w(px(200.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(13.5))
                .font_weight(if selected {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::MEDIUM
                })
                .text_color(title_color)
                .child(pr.title.clone()),
        );

    if show_author {
        row = row.child(
            div()
                .w(px(84.0))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.0))
                .text_color(if selected {
                    DARK.text_secondary
                } else {
                    DARK.muted
                })
                .child(pr.author_login().to_string()),
        );
    }

    if show_reviewer {
        row = row.child(
            div()
                .w(px(88.0))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.0))
                .font_weight(if selected {
                    gpui::FontWeight::MEDIUM
                } else {
                    gpui::FontWeight::NORMAL
                })
                .text_color(if selected {
                    DARK.amber_bright
                } else {
                    DARK.amber
                })
                .child(reviewer),
        );
    }

    if show_branch {
        row = row.child(
            div()
                .w(px(176.0))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(11.5))
                .font_family("Menlo")
                .text_color(if selected {
                    DARK.list_branch_sel
                } else {
                    DARK.list_branch
                })
                .child(pr.head_ref_name.clone()),
        );
    }

    // Diff +/- stats
    let stats = if pr.partial {
        div()
            .w(px(98.0))
            .flex_none()
            .flex()
            .justify_end()
            .text_xs()
            .text_color(DARK.faint)
            .child("Loading")
    } else {
        div()
            .w(px(98.0))
            .flex_none()
            .flex()
            .flex_row()
            .justify_end()
            .gap_2()
            .text_size(px(11.5))
            .font_family("Menlo")
            .font_weight(if selected {
                gpui::FontWeight::SEMIBOLD
            } else {
                gpui::FontWeight::NORMAL
            })
            .child(
                div()
                    .text_color(if selected {
                        DARK.green_bright
                    } else {
                        DARK.green
                    })
                    .child(format!("+{}", pr.additions)),
            )
            .child(
                div()
                    .text_color(if selected { DARK.red_bright } else { DARK.red })
                    .child(format!("-{}", pr.deletions)),
            )
    };

    row.child(stats).into_any_element()
}

fn render_footer(app: &SupApp, _cx: &mut Context<SupApp>) -> AnyElement {
    let count_text = if app.filtered.len() != app.prs.len() {
        format!("{} of {} pull requests", app.filtered.len(), app.prs.len())
    } else {
        format!("{} pull requests", app.prs.len())
    };

    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(DARK.text_secondary)
                .child(count_text),
        );

    if let Some(status) = &app.action_status {
        let is_err = status.starts_with("Error");
        left = left.child(
            div()
                .px_2()
                .py_0p5()
                .rounded_full()
                .bg(if is_err { DARK.del_bg } else { DARK.add_bg })
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if is_err {
                    DARK.red_bright
                } else {
                    DARK.green_bright
                })
                .child(status.clone()),
        );
    } else if app.refreshing {
        left = left.child(
            div()
                .text_xs()
                .text_color(DARK.amber)
                .child("Refreshing…"),
        );
    } else if app.warm_in_flight > 0 && app.warm_total > 0 {
        left = left.child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(DARK.amber))
                .child(
                    div()
                        .text_xs()
                        .text_color(DARK.muted)
                        .child(format!(
                            "Warming cache {}/{}",
                            app.warm_done.min(app.warm_total),
                            app.warm_total
                        )),
                ),
        );
    } else if let Some(fresh) = app.freshness_text() {
        left = left.child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(DARK.green))
                .child(div().text_xs().text_color(DARK.muted).child(fresh)),
        );
    }

    let hint = |k: &'static str, desc: &'static str| {
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(keycap(k))
            .child(div().text_size(px(11.0)).text_color(DARK.faint).child(desc))
    };

    let right = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .child(hint("⌘K", "Commands"))
        .child(hint("/", "Filter"))
        .child(hint("Space", "Preview"))
        .child(hint("m", "Merge"))
        .child(hint("Enter", "Open"))
        .child(hint("?", "Shortcuts"));

    div()
        .w_full()
        .h(px(34.0))
        .px_4()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .bg(DARK.surface)
        .border_t_1()
        .border_color(DARK.border)
        .child(left)
        .child(right)
        .into_any_element()
}

pub fn render_help_overlay(cx: &mut Context<SupApp>) -> AnyElement {
    let sections: [(&'static str, &'static [(&'static str, &'static str)]); 4] = [
        (
            "Navigation",
            &[
                ("j / ↓", "Move down"),
                ("k / ↑", "Move up"),
                ("g / G", "Top / bottom"),
                ("Enter / v", "Open pull request"),
                ("d", "Open diff"),
            ],
        ),
        (
            "Filter & Sort",
            &[
                ("/", "Filter (#repo @rev !author)"),
                ("s / S", "Cycle status"),
                ("p / P", "Cycle repository"),
                ("a / r", "My PRs / My reviews"),
                ("Click col", "Sort / reverse column"),
            ],
        ),
        (
            "Actions",
            &[
                ("o / O", "Open in browser / open all"),
                ("c", "Copy pull request link"),
                ("R", "Refresh list"),
            ],
        ),
        (
            "General",
            &[
                ("?", "Toggle shortcuts"),
                ("Esc", "Clear filter or quit"),
                ("q / ⌘Q", "Quit"),
            ],
        ),
    ];

    let render_col = |secs: &[(&'static str, &'static [(&'static str, &'static str)])]| {
        let mut col = div().flex().flex_col().gap_4().w(px(280.0));
        for (title, items) in secs {
            let mut sec = div().flex().flex_col().gap_1p5().child(
                div()
                    .text_size(px(11.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(DARK.accent)
                    .mb_0p5()
                    .child(*title),
            );
            for (k, desc) in *items {
                sec = sec.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(80.0))
                                .flex_none()
                                .text_xs()
                                .font_family("Menlo")
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(DARK.amber)
                                .child(*k),
                        )
                        .child(div().text_xs().text_color(DARK.text_secondary).child(*desc)),
                );
            }
            col = col.child(sec);
        }
        col
    };

    div()
        .id("help-backdrop")
        .absolute()
        .inset_0()
        .bg(DARK.modal_backdrop())
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(|this, _, _, cx| {
            this.help_mode = false;
            cx.notify();
        }))
        .child(
            div()
                .id("help-card")
                .on_click(|_, _, _| {})
                .p_6()
                .rounded_xl()
                .bg(DARK.surface)
                .border_1()
                .border_color(DARK.border_strong)
                .flex()
                .flex_col()
                .gap_5()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_base()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(DARK.text_bright)
                                .child("Keyboard Shortcuts"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(DARK.muted)
                                .child("Esc to close"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_6()
                        .child(render_col(&sections[..2]))
                        .child(render_col(&sections[2..])),
                ),
        )
        .into_any_element()
}
