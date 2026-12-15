//! PR list view: refined typography-first desktop UI supporting all 34 Rex themes (Dark & Light)
//! with virtualized `uniform_list`, official `sup` SVG logo, GPU spinning loader, and top-right filter.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    Styled, Window, div, prelude::*, px, uniform_list,
};

use crate::assets::{refresh_icon, search_icon, spinner_icon, sup_logo};
use crate::model::{PR, StatusKind, get_reviewer};
use crate::sort::SortColumn;
use crate::theme::{Theme, current_theme};
use crate::ui::SupApp;

const COL_STATUS: f32 = 84.0;
const COL_REPO: f32 = 128.0;
const COL_NUM: f32 = 48.0;
const COL_AUTHOR: f32 = 96.0;
const COL_REVIEWER: f32 = 96.0;
const COL_BRANCH: f32 = 196.0;
const COL_SIZE: f32 = 94.0;

pub fn render_list_screen(
    app: &mut SupApp,
    window: &mut Window,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let t = current_theme();
    let win_w = window.viewport_size().width.as_f32();
    let show_branch = win_w >= 1140.0;
    let show_reviewer = win_w >= 940.0;
    let show_author = win_w >= 800.0;

    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(t.bg)
        .text_color(t.text)
        .child(render_top_bar(app, t, cx))
        .child(render_table_header(
            app,
            t,
            show_author,
            show_reviewer,
            show_branch,
            cx,
        ))
        .child(render_table_body(
            app,
            t,
            show_author,
            show_reviewer,
            show_branch,
            cx,
        ))
        .child(render_footer(app, t))
        .into_any_element()
}

fn hairline(t: Theme) -> impl IntoElement {
    div()
        .w(px(1.0))
        .h(px(14.0))
        .mx_1()
        .bg(t.border)
        .flex_none()
}

fn render_top_bar(app: &SupApp, t: Theme, cx: &mut Context<SupApp>) -> AnyElement {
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

    // Refined borderless text control: no box or outline at rest; subtle hover wash.
    let text_ctl = |id: &'static str, label: &'static str, shortcut: &'static str, active: bool| {
        div()
            .id(id)
            .cursor_pointer()
            .h(px(26.0))
            .px_2()
            .rounded_sm()
            .flex()
            .items_center()
            .gap_1p5()
            .text_xs()
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if active { t.accent } else { t.muted })
            .when(active, |s| s.bg(t.accent_bg))
            .hover(move |s| s.bg(t.surface_alt).text_color(t.text_bright))
            .child(label)
            .when(!shortcut.is_empty(), |s| {
                s.child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(if active { t.accent } else { t.faint })
                        .child(shortcut),
                )
            })
    };

    // Left: official sup SVG logo, quiet org context, and refined text filter/action controls
    let left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .min_w_0()
        .flex_1()
        // Brand logo + org
        .child(
            div()
                .flex()
                .items_center()
                .gap_2p5()
                .flex_none()
                .child(sup_logo(26.0, t.text_bright))
                .child(
                    div()
                        .max_w(px(200.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_xs()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(t.muted)
                        .child(org_label),
                )
                .when(app.demo_mode, |s| {
                    s.child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.accent)
                            .child("DEMO"),
                    )
                }),
        )
        .child(hairline(t))
        // Quiet text filter controls
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .flex_none()
                .child(
                    text_ctl("btn-my-prs", "My PRs", "a", my_prs_on).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.toggle_my_prs(cx);
                        },
                    )),
                )
                .child(
                    text_ctl("btn-my-reviews", "Reviews", "r", my_rev_on).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.toggle_my_reviews(cx);
                        },
                    )),
                )
                .child(
                    text_ctl(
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
                    text_ctl(
                        "btn-repo",
                        "Repo",
                        "p",
                        app.filter.repo_filter_index.is_some(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cycle_repo_filter(1, cx);
                    })),
                ),
        )
        .child(hairline(t))
        // Quiet text utility controls
        .child(
            div()
                .flex()
                .items_center()
                .gap_0p5()
                .flex_none()
                .child(
                    text_ctl("btn-palette", "Commands", "⌘K", app.palette.is_some()).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.open_palette(cx);
                        }),
                    ),
                )
                .child(
                    text_ctl("btn-theme", "Theme", "t", app.theme_modal.is_some()).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.open_theme_modal(cx);
                        }),
                    ),
                )
                .child(
                    div()
                        .id("btn-refresh")
                        .cursor_pointer()
                        .w(px(26.0))
                        .h(px(26.0))
                        .rounded_sm()
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(move |s| s.bg(t.surface_alt))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.start_refresh(cx);
                        }))
                        .child(if app.refreshing {
                            spinner_icon(13.0, t.amber).into_any_element()
                        } else {
                            refresh_icon(13.0, t.muted).into_any_element()
                        }),
                )
                .child(
                    div()
                        .id("btn-help")
                        .cursor_pointer()
                        .h(px(26.0))
                        .px_1p5()
                        .rounded_sm()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if app.help_mode { t.accent } else { t.faint })
                        .hover(move |s| s.bg(t.surface_alt).text_color(t.text_bright))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.help_mode = !this.help_mode;
                            cx.notify();
                        }))
                        .child("?"),
                ),
        );

    // Top Right: Filter bar
    let right = if app.filter_mode {
        let query_text = if app.filter.filter_text.is_empty() {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .flex_1()
                .child(div().w(px(1.5)).h(px(14.0)).rounded_xs().bg(t.accent))
                .child(
                    div()
                        .ml_1p5()
                        .text_xs()
                        .text_color(t.faint)
                        .child("title, #repo, @reviewer, !author…"),
                )
        } else {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(
                    div()
                        .text_xs()
                        .text_color(t.text_bright)
                        .child(app.filter.filter_text.clone()),
                )
                .child(
                    div()
                        .ml_0p5()
                        .w(px(1.5))
                        .h(px(14.0))
                        .rounded_xs()
                        .bg(t.accent),
                )
        };

        div()
            .flex()
            .items_center()
            .justify_between()
            .flex_none()
            .w(px(280.0))
            .h(px(28.0))
            .px_2p5()
            .rounded_md()
            .bg(t.bg)
            .border_1()
            .border_color(t.accent)
            .gap_2()
            .child(search_icon(12.0, t.accent))
            .child(query_text)
            .child(div().text_size(px(10.0)).text_color(t.faint).child("esc"))
            .into_any_element()
    } else if !active_filters.is_empty() {
        let mut chips = div()
            .flex()
            .items_center()
            .justify_end()
            .gap_1p5()
            .flex_none();
        for label in active_filters {
            chips = chips.child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .bg(t.accent_bg)
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.accent)
                    .child(label),
            );
        }
        chips = chips.child(
            div()
                .id("clear-filters")
                .cursor_pointer()
                .px_1p5()
                .py_0p5()
                .rounded_sm()
                .text_xs()
                .text_color(t.muted)
                .hover(move |s| s.text_color(t.text_bright).bg(t.surface_alt))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.clear_all_filters(cx);
                }))
                .child("Clear"),
        );
        chips.into_any_element()
    } else {
        div()
            .id("open-filter-btn")
            .cursor_pointer()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .w(px(240.0))
            .h(px(28.0))
            .px_2p5()
            .rounded_md()
            .bg(t.bg)
            .border_1()
            .border_color(t.divider)
            .hover(move |s| s.border_color(t.border_strong))
            .on_click(cx.listener(|this, _, _, cx| {
                this.filter_mode = true;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(search_icon(12.0, t.faint))
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.faint)
                            .child("Filter pull requests…"),
                    ),
            )
            .child(div().text_size(px(10.5)).text_color(t.faint).child("/"))
            .into_any_element()
    };

    div()
        .w_full()
        .h(px(48.0))
        .px_4()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .bg(t.surface)
        .border_b_1()
        .border_color(t.border)
        .child(left)
        .child(right)
        .into_any_element()
}

fn render_table_header(
    app: &SupApp,
    t: Theme,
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
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if active { t.accent } else { t.faint })
                .hover(move |s| s.text_color(t.text))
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
        .bg(t.bg)
        .border_b_1()
        .border_color(t.border)
        .child(hdr_btn(SortColumn::Status, Some(COL_STATUS), false, cx))
        .child(hdr_btn(SortColumn::Repo, Some(COL_REPO), false, cx))
        .child(hdr_btn(SortColumn::Number, Some(COL_NUM), true, cx))
        .child(hdr_btn(SortColumn::Title, None, false, cx));

    if show_author {
        row = row.child(hdr_btn(SortColumn::Author, Some(COL_AUTHOR), false, cx));
    }
    if show_reviewer {
        row = row.child(hdr_btn(
            SortColumn::Reviewer,
            Some(COL_REVIEWER),
            false,
            cx,
        ));
    }
    if show_branch {
        row = row.child(hdr_btn(SortColumn::Branch, Some(COL_BRANCH), false, cx));
    }
    row = row.child(hdr_btn(SortColumn::Size, Some(COL_SIZE), true, cx));

    row.into_any_element()
}

fn render_table_body(
    app: &mut SupApp,
    t: Theme,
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
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.red)
                    .child(format!("Could not load pull requests: {err}")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted)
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
            .gap_2p5()
            .child(spinner_icon(16.0, t.accent))
            .child(
                div()
                    .text_sm()
                    .text_color(t.muted)
                    .child("Loading pull requests"),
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
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text_secondary)
                    .child("No pull requests match the current filter"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted)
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
                    let t = current_theme();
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
                                t,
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
    t: Theme,
    show_author: bool,
    show_reviewer: bool,
    show_branch: bool,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let status_fg = t.status_color(kind);
    let reviewer = get_reviewer(pr).to_string();
    let is_draft = pr.is_draft;

    let title_color = if selected {
        t.text_bright
    } else if is_draft {
        t.muted
    } else {
        t.text
    };

    let mut row = div()
        .id(ix)
        .relative()
        .w_full()
        .h(px(36.0))
        .px_4()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .cursor_pointer()
        .border_b_1()
        .border_color(t.divider)
        .bg(if selected { t.row_selected } else { t.bg })
        .when(selected, |s| {
            s.child(
                div()
                    .absolute()
                    .left_0()
                    .top_1()
                    .bottom_1()
                    .w(px(2.5))
                    .rounded_r_sm()
                    .bg(t.accent),
            )
        })
        .when(!selected, |s| s.hover(move |h| h.bg(t.surface_hover)))
        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _window, cx| {
            let was_selected = this.cursor == ix;
            this.select_row(ix, cx);
            if was_selected || event.click_count() >= 2 {
                this.open_selected_pr(false, cx);
            }
        }))
        // Clean typographic status label — no dot, no containing pill
        .child(
            div()
                .w(px(COL_STATUS))
                .flex_none()
                .text_size(px(12.0))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(status_fg)
                .child(kind.label()),
        )
        // Repository
        .child(
            div()
                .w(px(COL_REPO))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if selected { t.text } else { t.muted })
                .child(pr.repository.name.clone()),
        )
        // PR number (directly left of title)
        .child(
            div()
                .w(px(COL_NUM))
                .flex_none()
                .flex()
                .justify_end()
                .text_size(px(12.0))
                .font_family("Menlo")
                .font_weight(if selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if selected { t.text_secondary } else { t.faint })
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
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(title_color)
                .child(pr.title.clone()),
        );

    if show_author {
        row = row.child(
            div()
                .w(px(COL_AUTHOR))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.0))
                .text_color(if selected { t.text_secondary } else { t.muted })
                .child(pr.author_login().to_string()),
        );
    }

    if show_reviewer {
        row = row.child(
            div()
                .w(px(COL_REVIEWER))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.0))
                .font_weight(FontWeight::NORMAL)
                .text_color(if reviewer.is_empty() {
                    t.faint
                } else if selected {
                    t.text_secondary
                } else {
                    t.muted
                })
                .child(reviewer),
        );
    }

    if show_branch {
        row = row.child(
            div()
                .w(px(COL_BRANCH))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(11.5))
                .font_family("Menlo")
                .text_color(if is_draft {
                    t.faint
                } else if selected {
                    t.text_secondary
                } else {
                    t.faint
                })
                .child(pr.head_ref_name.clone()),
        );
    }

    // +/- stats (monospaced tabular)
    let stats_el = if pr.partial {
        div()
            .w(px(COL_SIZE))
            .flex_none()
            .flex()
            .justify_end()
            .text_xs()
            .font_family("Menlo")
            .text_color(t.faint)
            .child("—")
    } else {
        div()
            .w(px(COL_SIZE))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .gap_1p5()
            .text_size(px(11.5))
            .font_family("Menlo")
            .font_weight(if selected {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .child(
                div()
                    .text_color(if is_draft || pr.additions == 0 {
                        t.faint
                    } else {
                        t.green_bright
                    })
                    .child(format!("+{}", pr.additions)),
            )
            .child(
                div()
                    .text_color(if is_draft || pr.deletions == 0 {
                        t.faint
                    } else {
                        t.red_bright
                    })
                    .child(format!("-{}", pr.deletions)),
            )
    };
    row = row.child(stats_el);

    row.into_any_element()
}

fn render_footer(app: &SupApp, t: Theme) -> AnyElement {
    let total = app.prs.len();
    let shown = app.filtered.len();
    let count_text = if shown != total {
        format!("{shown} of {total} pull requests")
    } else if total == 1 {
        "1 pull request".to_string()
    } else {
        format!("{total} pull requests")
    };

    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2p5()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_secondary)
                .child(count_text),
        );

    if let Some(status) = &app.action_status {
        let is_err = status.starts_with("Error");
        left = left.child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(if is_err { t.red_bright } else { t.green_bright })
                .child(status.clone()),
        );
    } else if app.refreshing {
        // Crisp GPU-spinning loader symbol instead of "Refreshing..." text
        left = left.child(spinner_icon(13.0, t.amber));
    } else if app.warm_in_flight > 0 && app.warm_total > 0 {
        left = left.child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(spinner_icon(11.0, t.muted))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_family("Menlo")
                        .text_color(t.faint)
                        .child(format!(
                            "{}/{}",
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
                .gap_2()
                .child(div().text_size(px(11.0)).text_color(t.faint).child("·"))
                .child(div().text_xs().text_color(t.faint).child(fresh)),
        );
    }

    let hint = |k: &'static str, desc: &'static str| {
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.muted)
                    .child(k),
            )
            .child(div().text_size(px(11.0)).text_color(t.faint).child(desc))
    };

    let right = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .child(hint("⌘K", "Commands"))
        .child(hint("t", "Theme"))
        .child(hint("Space", "Preview"))
        .child(hint("m", "Merge"))
        .child(hint("Enter", "Open"))
        .child(hint("?", "Shortcuts"));

    div()
        .w_full()
        .h(px(32.0))
        .px_4()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .bg(t.surface)
        .border_t_1()
        .border_color(t.border)
        .child(left)
        .child(right)
        .into_any_element()
}

pub fn render_help_overlay(cx: &mut Context<SupApp>) -> AnyElement {
    let t = current_theme();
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
                ("⌘K", "Command palette"),
                ("m", "Merge pull request"),
                ("o / O", "Open in browser / open all"),
                ("c", "Copy pull request link"),
                ("R", "Refresh list"),
            ],
        ),
        (
            "General",
            &[
                ("t", "Switch Rex theme"),
                ("Space", "Toggle split preview"),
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
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.accent)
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
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.amber)
                                .child(*k),
                        )
                        .child(div().text_xs().text_color(t.text_secondary).child(*desc)),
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
        .bg(t.modal_backdrop())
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
                .bg(t.surface)
                .border_1()
                .border_color(t.border_strong)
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
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.text_bright)
                                .child("Keyboard Shortcuts"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(t.muted)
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
