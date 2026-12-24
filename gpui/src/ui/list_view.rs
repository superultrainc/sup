//! PR list view: calm, breathable typography-first desktop UI supporting all 34 built-in themes (Dark & Light)
//! with virtualized `uniform_list`, official `sup` SVG logo, GPU spinning loader, and top-right filter.

use std::sync::OnceLock;

use gpui::{
    AnimationExt, AnyElement, Context, FontFeatureTag, FontFeatures, FontWeight,
    InteractiveElement, IntoElement, ParentElement, SharedString, SpringAnimation, SpringConfig,
    Styled, Window, WindowControlArea, div, list, prelude::*, px,
};

use crate::assets::{
    check_icon, chevron_down_icon, chevron_up_icon, comment_icon, copy_icon, external_icon,
    github_icon, refresh_icon, search_icon, slash_key_icon, sort_arrows_icon, spinner_icon,
    sup_logo_embossed, x_icon,
};
use crate::github::{self, GhAuthProblem};
use crate::model::{PR, StatusKind, get_reviewer};
use crate::sort::SortColumn;
use crate::theme::{TRANSPARENT, Theme, current_theme, mix, with_alpha};
use crate::ui::row_hints::keep_row_hints;
use crate::ui::squircle::{
    native_pane_glass, squircle_border, squircle_fill, squircle_hover_fill, squircle_surface,
    squircle_surface_clipped,
};
use crate::ui::text_input::render_single_line_input;
use crate::ui::{DeviceAuthState, SupApp};

const COL_GAP: f32 = 16.0;

#[derive(Clone, Copy)]
struct ColumnVis {
    /// Original AUTHOR column — stays continuously mounted in Preview on wide lists,
    /// or fades gracefully via `fade_slot` on narrower windows so Title + diff stats stay readable.
    keep_author: bool,
    full_author: bool,
    /// Full-width secondary columns animated in lockstep with the unified preview spring.
    full_reviewer: bool,
    full_branch: bool,
    /// Diff `+/-` column — stays continuously mounted in both full-width and Preview mode.
    show_size: bool,
    /// `1.0` at full width, `0.0` in Preview (`1.0 - preview_progress`).
    open_frac: f32,
}

fn fade_slot(col_w: f32, open_frac: f32, child: impl IntoElement) -> AnyElement {
    let alpha = ((open_frac - 0.55) / 0.45).clamp(0.0, 1.0);
    div()
        .w(px((col_w + COL_GAP) * open_frac))
        .flex_none()
        .overflow_hidden()
        .flex()
        .items_center()
        .child(
            div()
                .pl(px(COL_GAP))
                .w(px(col_w + COL_GAP))
                .flex_none()
                .opacity(alpha)
                .child(child),
        )
        .into_any_element()
}

fn tabular_nums() -> FontFeatures {
    static TNUM: OnceLock<FontFeatures> = OnceLock::new();
    TNUM.get_or_init(|| {
        FontFeatures::new([(FontFeatureTag::new(*b"tnum").expect("valid tnum tag"), 1)])
    })
    .clone()
}

const COL_STATUS: f32 = 94.0;
const COL_REPO: f32 = 132.0;
const COL_NUM: f32 = 56.0;
const COL_AUTHOR: f32 = 112.0;
const COL_REVIEWER: f32 = 128.0;
const COL_BRANCH: f32 = 176.0;
const COL_SIZE: f32 = 98.0;

const PREVIEW_MIN_W: f32 = 360.0;
/// Below about 610 the +/- column is pushed out of the list.
const PREVIEW_LIST_MIN_W: f32 = 640.0;

/// Preview pane width: the dragged width if there is one, held between its limits.
fn preview_width(win_w: f32, inner_w: f32, gap: f32, dragged: Option<f32>) -> f32 {
    let default = (win_w * 0.42).clamp(420.0, 620.0).min(inner_w);
    // The default stays reachable in windows too narrow for the list's minimum.
    let max = (inner_w - gap - PREVIEW_LIST_MIN_W).max(default);
    dragged.map_or(default, |w| w.clamp(PREVIEW_MIN_W, max))
}

struct PreviewDivider;

/// gpui draws a view under the pointer during a drag; the divider needs none.
struct NoDragImage;

impl gpui::Render for NoDragImage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// Invisible strip over the gap between the list and the preview.
fn render_preview_divider(preview_w: f32, is_glass: bool, cx: &mut Context<SupApp>) -> AnyElement {
    let (strip_w, right) = if is_glass {
        (14.0, 10.0 + preview_w - 2.0)
    } else {
        (9.0, preview_w - 5.0)
    };
    div()
        .id("preview-divider")
        .absolute()
        .top(px(if is_glass { 28.0 } else { 0.0 }))
        .bottom_0()
        .right(px(right))
        .w(px(strip_w))
        .cursor_col_resize()
        .block_mouse_except_scroll()
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(move |this, ev: &gpui::MouseDownEvent, _, _| {
                this.preview_grab = ev.position.x.as_f32() + preview_w;
            }),
        )
        .on_drag(PreviewDivider, |_, _, _, cx| cx.new(|_| NoDragImage))
        .on_drag_move(
            cx.listener(|this, ev: &gpui::DragMoveEvent<PreviewDivider>, _, cx| {
                this.preview_w = Some(this.preview_grab - ev.event.position.x.as_f32());
                this.preview_w_unsaved = true;
                cx.notify();
            }),
        )
        .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
            if ev.click_count() == 2 {
                this.preview_w = None;
                this.save_preview_width();
                cx.notify();
            }
        }))
        .into_any_element()
}

pub fn render_list_screen(
    app: &mut SupApp,
    stage: f32,
    window: &mut Window,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let t = current_theme();
    let is_glass = crate::theme::current_material().is_glass();
    let win_w = window.viewport_size().width.as_f32();
    let outer_px = if is_glass { 10.0 } else { 0.0 };
    let inner_w = (win_w - outer_px * 2.0).max(460.0);
    let pane_gap = if is_glass { 10.0 } else { 0.0 };
    let preview_w = preview_width(win_w, inner_w, pane_gap, app.preview_w);
    if app.preview_w_unsaved {
        // Keep what is on screen, so a drag past a limit doesn't come back in a bigger window.
        app.preview_w = app.preview_w.map(|_| preview_w);
        if !cx.has_active_drag() {
            app.save_preview_width();
        }
    }

    let p1 = stage.clamp(0.0, 1.0);
    let p2 = (stage - 1.0).clamp(0.0, 1.0);
    let open_frac = (1.0 - p1).clamp(0.0, 1.0);

    // Keep +/- diff numbers continuously mounted across full-width <-> Preview (and AUTHOR too on
    // wide lists) while REVIEWER & BRANCH fade softly as their slots collapse.
    let cols = ColumnVis {
        keep_author: win_w - preview_w >= 765.0,
        full_author: win_w >= 860.0,
        full_reviewer: win_w >= 1020.0,
        full_branch: win_w >= 1480.0,
        show_size: win_w >= 760.0,
        open_frac,
    };

    let table_header = render_table_header(app, t, cols, cx);
    let table_body = render_table_body(app, t, cols, cx);

    let native_pane = crate::macos_app::has_native_pane_glass();
    let want_detail = app.detail.is_some() && (p2 > 0.001 || (!app.preview_on && stage > 0.001));
    let has_right_pane = want_detail || p1 > 0.001 || app.preview_on;
    let active_pane_count = if has_right_pane { 2 } else { 1 };
    let left_pane_opacity = if p2 <= 0.001 {
        1.0
    } else {
        (1.0 - p2 * 1.15).clamp(0.0, 1.0)
    };

    let left_inner = if is_glass {
        let table_card = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .rounded(px(20.0))
            .shadow(t.pane_drop_shadow())
            .when(native_pane, |s| {
                s.child(native_pane_glass(
                    0,
                    active_pane_count,
                    20.0,
                    left_pane_opacity,
                ))
            })
            .when(!native_pane, |s| {
                s.child(squircle_fill(20.0, t.pane_bg(), t.pane_top_sheen()))
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .m(px(2.0))
                    .flex()
                    .flex_col()
                    .rounded(px(18.0))
                    .overflow_hidden()
                    .child(table_body),
            )
            .when(!native_pane, |s| {
                s.child(squircle_border(
                    20.0,
                    Some(t.pane_outer_groove()),
                    t.pane_border(),
                    Some(t.pane_top_highlight()),
                ))
            });

        let show_header = app
            .error
            .as_deref()
            .and_then(github::classify_gh_error)
            .is_none();
        div()
            .size_full()
            .flex()
            .flex_col()
            .when(show_header, |s| s.child(table_header))
            .child(table_card)
    } else {
        let show_header = app
            .error
            .as_deref()
            .and_then(github::classify_gh_error)
            .is_none();
        div()
            .size_full()
            .flex()
            .flex_col()
            .when(show_header, |s| s.child(table_header))
            .child(table_body)
    };

    let gap_w = if is_glass {
        pane_gap * p1 * (1.0 - p2)
    } else {
        0.0
    };
    let right_w = preview_w * p1 + (inner_w - preview_w) * p2;
    let left_w = (inner_w - right_w - gap_w).max(0.0);
    let preview_list_w = (inner_w - preview_w - pane_gap).max(400.0);

    let left_col: AnyElement = if p2 <= 0.001 {
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(left_inner)
            .into_any_element()
    } else {
        // As Preview continues expanding to Full PR (stage 1.0 -> 2.0), the list pane glides
        // cleanly off to the left without compressing its columns.
        div()
            .w(px(left_w))
            .flex_none()
            .h_full()
            .overflow_hidden()
            .opacity((1.0 - p2 * 1.15).clamp(0.0, 1.0))
            .child(div().w(px(preview_list_w)).h_full().child(left_inner))
            .into_any_element()
    };

    // Prepare PR detail parts whenever transitioning to/from Full PR (both 0 <-> 2 and 1 <-> 2)
    let detail_parts = if want_detail {
        crate::ui::pr_view::render_pr_detail_parts(app, window, cx)
    } else {
        None
    };

    let mut body = div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_row()
        .when(is_glass, |s| s.px_2p5())
        .child(left_col);

    let mut merge_menu_overlay: Option<AnyElement> = None;
    let mut gallery_overlay: Option<AnyElement> = None;
    let mut detail_top_bar: Option<AnyElement> = None;
    let mut detail_footer: Option<AnyElement> = None;

    let is_sliding = (p1 > 0.001 && p1 < 0.999) || (p2 > 0.001 && p2 < 0.999);

    if let Some(parts) = detail_parts {
        detail_top_bar = Some(parts.top_bar);
        detail_footer = Some(parts.footer);
        merge_menu_overlay = parts.merge_menu;
        gallery_overlay = parts.gallery;

        let card_w = preview_w.max(right_w);
        let right_content: AnyElement = if app.preview_on {
            // Preview (1.0) <-> Full PR (2.0): smooth crossfade inside the exact same expanding glass card
            let prev_a = (1.0 - p2 * 2.2).clamp(0.0, 1.0);
            let det_a = ((p2 - 0.12) / 0.88).clamp(0.0, 1.0);
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .when(is_glass, |s| s.rounded(px(20.0)).overflow_hidden())
                .when(prev_a > 0.01, |s| {
                    s.child(
                        div()
                            .absolute()
                            .when(is_glass, |p| {
                                p.inset(px(2.0)).rounded(px(18.0)).overflow_hidden()
                            })
                            .when(!is_glass, |p| p.inset_0())
                            .opacity(prev_a)
                            .child(crate::ui::pr_view::render_preview_pane(app, window, cx)),
                    )
                })
                .child(
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .opacity(det_a)
                        .child(parts.pane_inner),
                )
                .into_any_element()
        } else {
            // Direct List (0.0) <-> Full PR (2.0): full PR glides cleanly in along the exact same slide pathway
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .when(is_glass, |s| s.rounded(px(20.0)).overflow_hidden())
                .child(parts.pane_inner)
                .into_any_element()
        };

        let right_col = div()
            .w(px(right_w))
            .ml(px(gap_w))
            .opacity(p1)
            .flex_none()
            .h_full()
            .when(is_sliding, |s| s.overflow_hidden())
            .flex()
            .flex_col()
            .when(is_glass, |s| s.pt(px(28.0 * (1.0 - p2))))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w(px(card_w))
                    .flex()
                    .flex_col()
                    .when(is_glass, |s| {
                        s.rounded(px(20.0))
                            .shadow(t.pane_drop_shadow())
                            .when(native_pane, |p| p.child(native_pane_glass(1, 2, 20.0, p1)))
                            .when(!native_pane, |p| {
                                p.child(squircle_fill(20.0, t.pane_bg(), t.pane_top_sheen()))
                            })
                    })
                    .when(!is_glass, |s| s.border_l_1().border_color(t.border))
                    .child(right_content)
                    .when(is_glass && !native_pane, |s| {
                        s.child(squircle_border(
                            20.0,
                            Some(t.pane_outer_groove()),
                            t.pane_border(),
                            Some(t.pane_top_highlight()),
                        ))
                    }),
            );
        body = body.child(right_col);
    } else if p1 > 0.001 || app.preview_on {
        let preview_col = div()
            .w(px(right_w))
            .ml(px(gap_w))
            .opacity(p1)
            .flex_none()
            .h_full()
            .when(is_sliding, |s| s.overflow_hidden())
            .flex()
            .flex_col()
            .when(is_glass, |s| s.pt(px(28.0)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w(px(preview_w))
                    .flex()
                    .flex_col()
                    .when(is_glass, |s| {
                        s.rounded(px(20.0))
                            .shadow(t.pane_drop_shadow())
                            .when(native_pane, |p| p.child(native_pane_glass(1, 2, 20.0, p1)))
                            .when(!native_pane, |p| {
                                p.child(squircle_fill(20.0, t.pane_bg(), t.pane_top_sheen()))
                            })
                    })
                    .when(!is_glass, |s| s.border_l_1().border_color(t.border))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .when(is_glass, |s| {
                                s.m(px(2.0)).rounded(px(18.0)).overflow_hidden()
                            })
                            .when(!is_glass, |s| s.w_full())
                            .child(crate::ui::pr_view::render_preview_pane(app, window, cx)),
                    )
                    .when(is_glass && !native_pane, |s| {
                        s.child(squircle_border(
                            20.0,
                            Some(t.pane_outer_groove()),
                            t.pane_border(),
                            Some(t.pane_top_highlight()),
                        ))
                    }),
            );
        body = body.child(preview_col);
        if app.preview_on && !is_sliding {
            body = body.child(render_preview_divider(preview_w, is_glass, cx));
        }
    }

    let bar_t = if detail_top_bar.is_some() {
        if app.preview_on {
            p2
        } else {
            (stage * 0.5).clamp(0.0, 1.0)
        }
    } else {
        0.0
    };

    let top_bar: AnyElement = if let Some(det_top) = detail_top_bar {
        div()
            .relative()
            .w_full()
            .h(px(50.0))
            .flex_none()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .opacity((1.0 - bar_t).clamp(0.0, 1.0))
                    .child(render_top_bar(app, t, win_w, cx)),
            )
            .child(div().absolute().inset_0().opacity(bar_t).child(det_top))
            .into_any_element()
    } else {
        render_top_bar(app, t, win_w, cx)
    };

    let footer: AnyElement = if let Some(det_ftr) = detail_footer {
        div()
            .relative()
            .w_full()
            .h(px(32.0))
            .flex_none()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .opacity((1.0 - bar_t).clamp(0.0, 1.0))
                    .child(render_footer(app, t, cx)),
            )
            .child(div().absolute().inset_0().opacity(bar_t).child(det_ftr))
            .into_any_element()
    } else {
        render_footer(app, t, cx)
    };

    let mut page = div()
        .size_full()
        .relative()
        .flex()
        .flex_col()
        .bg(t.window_bg())
        .text_color(t.text)
        .child(top_bar)
        .child(body)
        .child(footer);

    if let Some(menu) = merge_menu_overlay {
        page = page.child(menu);
    }
    if let Some(gal) = gallery_overlay {
        page = page.child(gal);
    }

    page.into_any_element()
}

fn render_top_bar(app: &SupApp, t: Theme, win_w: f32, cx: &mut Context<SupApp>) -> AnyElement {
    let my_prs_on = !app.current_user.is_empty()
        && app.filter.author_filter == format!("!{}", app.current_user);
    let my_rev_on = !app.current_user.is_empty()
        && app.filter.author_filter == format!("@{}", app.current_user);
    let all_on = !my_prs_on && !my_rev_on;
    // Scope (`Mine` / `Reviews`) is already represented by the left segmented picker,
    // so don't duplicate `!user` / `@user` as a redundant badge over the Search capsule.
    let scope_token = if my_prs_on || my_rev_on {
        Some(app.filter.author_filter.as_str())
    } else {
        None
    };
    let extra_filters: Vec<String> = app
        .filter
        .active_labels()
        .into_iter()
        .filter(|lbl| scope_token != Some(lbl.as_str()))
        .collect();

    let is_glass = crate::theme::current_material().is_glass();
    let animate = !crate::theme::is_screenshot_mode();

    // Fixed-width segments with a single sliding 120Hz spring glass pill underneath
    const SEG_W: f32 = 68.0;
    const SEG_GAP: f32 = 2.0;
    let active_idx: f32 = if my_prs_on {
        1.0
    } else if my_rev_on {
        2.0
    } else {
        0.0
    };
    let thumb_left = 3.0 + active_idx * (SEG_W + SEG_GAP);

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
                "scope-pill-spring",
                SpringAnimation::new(SpringConfig::new(420.0, 34.0, 1.0))
                    .to(px(thumb_left))
                    .with_epsilon(0.25),
                |this, left| this.left(left),
            )
            .into_any_element()
    } else {
        thumb_base.into_any_element()
    };

    let scope_btn = |id: &'static str, label: &'static str, active: bool| {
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
            .font_weight(FontWeight::MEDIUM)
            .text_color(if active { t.text_bright } else { t.muted })
            .hover(move |s| s.text_color(t.text_bright))
            .active(|s| s.opacity(0.78))
            .child(label)
    };

    // Left: sliding capsule glass scope picker cleanly aligned beside the macOS traffic lights
    let left =
        div()
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .min_w_0()
            .flex_none()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .relative()
                    .p(px(3.0))
                    .rounded(px(15.0))
                    .child(squircle_surface(
                        15.0,
                        t.chrome_surface(),
                        if is_glass { TRANSPARENT } else { t.border },
                        None,
                    ))
                    .flex()
                    .items_center()
                    .gap(px(SEG_GAP))
                    .child(sliding_thumb)
                    .child(
                        scope_btn("btn-scope-all", "All", all_on).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.clear_all_filters(cx);
                            },
                        )),
                    )
                    .child(
                        scope_btn("btn-my-prs", "Mine", my_prs_on).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.toggle_my_prs(cx);
                            },
                        )),
                    )
                    .child(scope_btn("btn-my-reviews", "Reviews", my_rev_on).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.toggle_my_reviews(cx);
                        }),
                    )),
            );

    // Filter bar (anchored at top right — ONE persistent continuous-squircle spring capsule so
    // clicking, pressing `/`, and pressing `⌘F` all react identically with smooth spring width!)
    // Cap cleanly short of the centered Sup logo (`win_w / 2 - 76pt`).
    let clean_chip_label = |raw: &str| -> String {
        if let Some((main, count)) = raw.rsplit_once(" (")
            && count.ends_with(')')
        {
            main.to_string()
        } else {
            raw.to_string()
        }
    };

    let status_chip_info = |raw: &str| -> Option<(&'static str, StatusKind)> {
        match raw.to_ascii_lowercase().as_str() {
            "approved" => Some(("Approved", StatusKind::Approved)),
            "denied" => Some(("Denied", StatusKind::Denied)),
            "review" => Some(("Review", StatusKind::Review)),
            "commented" => Some(("Commented", StatusKind::Commented)),
            "open" => Some(("Open", StatusKind::Open)),
            "draft" => Some(("Draft", StatusKind::Draft)),
            _ => None,
        }
    };

    let max_search_w = ((win_w * 0.5) - 76.0).clamp(240.0, 520.0);
    let search_target_w: f32 = if app.filter_mode {
        let typed_w = app.filter_input.text.chars().count() as f32 * 7.6 + 98.0;
        typed_w.clamp(276.0, max_search_w)
    } else if !extra_filters.is_empty() {
        // Dynamically size capsule to fit all sleek borderless filter chips cleanly with zero cutoff
        let mut chips_w = 0.0_f32;
        for (idx, raw) in extra_filters.iter().enumerate() {
            if idx > 0 {
                chips_w += 5.0; // gap
            }
            let display = if let Some((lbl, _)) = status_chip_info(raw) {
                lbl.len()
            } else {
                clean_chip_label(raw).chars().count()
            };
            chips_w += 18.0 + display as f32 * 7.1;
        }
        (chips_w + 68.0).clamp(228.0, max_search_w)
    } else {
        228.0
    };

    let search_inner: AnyElement = if app.filter_mode {
        let query_text = render_single_line_input(
            &app.filter_input,
            "search-caret",
            "Search PRs, #repo, @reviewer…",
            px(12.5),
            14.5,
            t.text_bright,
            t.faint,
            t.accent,
        );

        let right_ctrl: AnyElement = if !app.filter_input.is_empty() {
            div()
                .id("clear-search-typing")
                .cursor_pointer()
                .size(px(20.0))
                .rounded_full()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .hover(move |s| s.bg(t.pill_active_bg()))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.filter_input.clear();
                        this.filter.filter_text.clear();
                        this.apply_filter(false);
                        cx.notify();
                    }),
                )
                .child(x_icon(10.0, t.muted))
                .into_any_element()
        } else {
            div()
                .relative()
                .h(px(18.0))
                .px(px(5.0))
                .rounded(px(5.5))
                .opacity(0.78)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(squircle_surface(
                    5.5,
                    t.keycap_fill(),
                    t.keycap_border(),
                    None,
                ))
                .child(
                    div()
                        .text_size(px(10.0))
                        .line_height(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.muted)
                        .child("Esc"),
                )
                .into_any_element()
        };

        div()
            .relative()
            .size_full()
            .pl(px(11.0))
            .pr(px(6.0))
            .cursor(gpui::CursorStyle::IBeam)
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(search_icon(12.5, t.text_secondary))
            .child(query_text)
            .child(right_ctrl)
            .into_any_element()
    } else if !extra_filters.is_empty() {
        let mut pills = div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .min_w_0()
            .overflow_hidden();
        for raw in &extra_filters {
            let chip: AnyElement = if let Some((status_lbl, kind)) = status_chip_info(raw) {
                let sc = t.status_color(kind);
                let fill = with_alpha(sc, if t.is_dark { 0.16 } else { 0.13 });
                div()
                    .relative()
                    .h(px(20.0))
                    .flex_none()
                    .px(px(8.0))
                    .rounded(px(10.0))
                    .child(squircle_surface(10.0, fill, TRANSPARENT, None))
                    .flex()
                    .items_center()
                    .text_size(px(11.5))
                    .line_height(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(sc)
                    .whitespace_nowrap()
                    .child(status_lbl)
                    .into_any_element()
            } else {
                let cleaned = clean_chip_label(raw);
                let (prefix, rest) = if let Some(r) = cleaned.strip_prefix('#') {
                    (Some("#"), r.to_string())
                } else if let Some(r) = cleaned.strip_prefix('@') {
                    (Some("@"), r.to_string())
                } else if let Some(r) = cleaned.strip_prefix('!') {
                    (Some("!"), r.to_string())
                } else {
                    (None, cleaned)
                };
                let fill = if is_glass {
                    with_alpha(t.text_bright, if t.is_dark { 0.085 } else { 0.075 })
                } else {
                    t.pill_active_bg()
                };
                div()
                    .relative()
                    .h(px(20.0))
                    .min_w_0()
                    .flex_shrink(1.0)
                    .px(px(8.0))
                    .rounded(px(10.0))
                    .child(squircle_surface(10.0, fill, TRANSPARENT, None))
                    .flex()
                    .items_center()
                    .text_size(px(11.5))
                    .line_height(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .when_some(prefix, |s, p| {
                        s.child(div().flex_none().text_color(t.faint).child(p))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(t.text_bright)
                            .child(rest),
                    )
                    .into_any_element()
            };
            pills = pills.child(chip);
        }

        div()
            .relative()
            .size_full()
            .pl(px(11.0))
            .pr(px(5.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .min_w_0()
                    .flex_1()
                    .child(search_icon(12.5, t.muted))
                    .child(pills),
            )
            .child(
                div()
                    .id("clear-filters")
                    .cursor_pointer()
                    .size(px(20.0))
                    .rounded_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(t.pill_active_bg()))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.filter_input.clear();
                        this.filter.filter_text.clear();
                        this.filter.repo_filter_index = None;
                        this.filter.status_filter_index = None;
                        if this.filter.author_filter != format!("!{}", this.current_user)
                            && this.filter.author_filter != format!("@{}", this.current_user)
                        {
                            this.filter.author_filter.clear();
                        }
                        this.filter_mode = false;
                        this.apply_filter(false);
                        cx.notify();
                    }))
                    .child(x_icon(10.0, t.muted)),
            )
            .into_any_element()
    } else {
        div()
            .relative()
            .size_full()
            .pl(px(11.0))
            .pr(px(6.0))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(search_icon(12.5, t.faint))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .line_height(px(14.0))
                            .text_color(t.muted)
                            .child("Search"),
                    ),
            )
            .child(
                div()
                    .relative()
                    .size(px(18.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(squircle_surface(
                        6.0,
                        t.keycap_fill(),
                        t.keycap_border(),
                        None,
                    ))
                    .child(slash_key_icon(10.5, t.muted)),
            )
            .into_any_element()
    };

    let has_chips = !app.filter_mode && !extra_filters.is_empty();
    let search_fill = if app.filter_mode {
        t.control_bg()
    } else {
        t.chrome_surface()
    };
    let search_border = if app.filter_mode {
        if is_glass {
            with_alpha(t.glass_rim, 0.50)
        } else {
            t.border_strong
        }
    } else if has_chips {
        if is_glass {
            with_alpha(t.glass_rim, 0.18)
        } else {
            t.border
        }
    } else if is_glass {
        TRANSPARENT
    } else {
        t.border
    };
    let search_shell = div()
        .id("search-pill-shell")
        .group("search-pill-grp")
        .relative()
        .cursor(if app.filter_mode {
            gpui::CursorStyle::IBeam
        } else {
            gpui::CursorStyle::PointingHand
        })
        .flex_none()
        .w(px(search_target_w))
        .h(px(30.0))
        .rounded(px(9.5))
        .when(app.filter_mode, |s| s.shadow(t.pill_shadow()))
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                // Focus immediately on mouse-down (native macOS NSTextField behavior) and stop
                // propagation so the root click-outside blur handler never fires.
                cx.stop_propagation();
                this.focus_search_input(cx);
            }),
        )
        .child(squircle_surface(15.0, search_fill, search_border, None))
        .when(!app.filter_mode, |s| {
            s.child(squircle_hover_fill(
                "search-pill-grp",
                15.0,
                t.surface_hover,
            ))
        })
        .child(search_inner);

    let filter_el: AnyElement = if animate {
        search_shell
            .with_spring(
                "search-pill-width",
                SpringAnimation::new(SpringConfig::new(380.0, 32.0, 1.0))
                    .to(px(search_target_w))
                    .with_epsilon(0.25),
                |this, w| this.w(w),
            )
            .into_any_element()
    } else {
        search_shell.into_any_element()
    };

    // Right: subtle loader only while refreshing + top-right search bar (theme & refresh via shortcuts/⌘K)
    let right = div()
        .relative()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .flex_none()
        .when(app.refreshing, |s| {
            s.child(spinner_icon("list-top-spin", 14.0, t.amber))
        })
        .child(filter_el);

    // Center: dark-debossed Sup logo locked dead-center in the window titlebar
    let center_logo = div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(div().mt(px(1.5)).child(sup_logo_embossed(
            31.0,
            t.is_dark,
            is_glass,
            t.text_bright,
        )));

    div()
        .relative()
        .w_full()
        .h(px(50.0))
        .pl(px(88.0))
        .pr(if is_glass { px(12.0) } else { px(24.0) })
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(gpui::MouseButton::Left, |ev, window, _cx| {
            if ev.click_count >= 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_4()
        .when(!is_glass, |s| s.border_b_1().border_color(t.border))
        .child(center_logo)
        .child(left)
        .child(right)
        .into_any_element()
}

fn render_table_header(
    app: &SupApp,
    t: Theme,
    cols: ColumnVis,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let sort = app.sort;

    let hdr_btn =
        |col: SortColumn, width: Option<f32>, align_right: bool, cx: &mut Context<SupApp>| {
            let active = sort.by == col;
            let label = col.header();
            let grp = SharedString::from(format!("hdr-grp-{}", col.name()));
            let mut el = div()
                .id(SharedString::from(format!("hdr-{}", col.name())))
                .group(grp.clone())
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if active { t.text_bright } else { t.faint })
                .hover(move |s| s.text_color(t.text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_sort(col, cx);
                }));

            if align_right {
                el = el.justify_end();
            }

            // Place chevron cleanly after left-aligned labels, or before right-aligned labels
            // so right-aligned numeric headers ("#", "+/−") align flush with their column values.
            let icon = if active {
                div()
                    .w(px(10.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if sort.reverse {
                        chevron_up_icon(10.0, t.text_secondary).into_any_element()
                    } else {
                        chevron_down_icon(10.0, t.text_secondary).into_any_element()
                    })
            } else {
                div()
                    .w(px(10.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(0.0)
                    .group_hover(grp, |s| s.opacity(0.85))
                    .child(sort_arrows_icon(10.0, t.muted))
            };
            if align_right {
                el = el.gap(px(5.0)).child(icon).child(label);
            } else {
                el = el.gap(px(5.0)).child(label).child(icon);
            }

            if let Some(w) = width {
                el = el.w(px(w)).flex_none();
            } else {
                el = el.flex_1().min_w(px(120.0));
            }
            el
        };

    // Single unified right-aligned "+/−" header with leading sort chevron so "+/−" sits flush over column values
    let size_active = sort.by == SortColumn::Size;
    let size_hdr = div()
        .id("hdr-size")
        .group("hdr-grp-size")
        .cursor_pointer()
        .w(px(COL_SIZE))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(5.0))
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(if size_active { t.text_bright } else { t.faint })
        .hover(move |s| s.text_color(t.text))
        .on_click(cx.listener(|this, _, _, cx| {
            this.pick_sort(SortColumn::Size, cx);
        }))
        .when(size_active, |s| {
            s.child(
                div()
                    .w(px(10.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if sort.reverse {
                        chevron_up_icon(10.0, t.text_secondary).into_any_element()
                    } else {
                        chevron_down_icon(10.0, t.text_secondary).into_any_element()
                    }),
            )
        })
        .when(!size_active, |s| {
            s.child(
                div()
                    .w(px(10.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(0.0)
                    .group_hover("hdr-grp-size", |g| g.opacity(0.85))
                    .child(sort_arrows_icon(10.0, t.muted)),
            )
        })
        .child("+/−");

    let is_glass = crate::theme::current_material().is_glass();
    let mut row = div()
        .w_full()
        .h(if is_glass { px(28.0) } else { px(34.0) })
        .px(px(24.0))
        .overflow_hidden()
        .flex()
        .flex_row()
        .items_center()
        .when(!is_glass, |s| s.border_b_1().border_color(t.border))
        .child(hdr_btn(SortColumn::Status, Some(COL_STATUS), false, cx))
        .child(hdr_btn(SortColumn::Repo, Some(COL_REPO), false, cx).ml(px(COL_GAP)))
        .child(hdr_btn(SortColumn::Number, Some(COL_NUM), true, cx).ml(px(COL_GAP)))
        .child(hdr_btn(SortColumn::Title, None, false, cx).ml(px(COL_GAP)));

    if cols.keep_author {
        row = row.child(hdr_btn(SortColumn::Author, Some(COL_AUTHOR), false, cx).ml(px(COL_GAP)));
    } else if cols.full_author && cols.open_frac > 0.002 {
        row = row.child(fade_slot(
            COL_AUTHOR,
            cols.open_frac,
            hdr_btn(SortColumn::Author, Some(COL_AUTHOR), false, cx),
        ));
    }
    if cols.full_reviewer && cols.open_frac > 0.002 {
        row = row.child(fade_slot(
            COL_REVIEWER,
            cols.open_frac,
            hdr_btn(SortColumn::Reviewer, Some(COL_REVIEWER), false, cx),
        ));
    }
    if cols.full_branch && cols.open_frac > 0.002 {
        row = row.child(fade_slot(
            COL_BRANCH,
            cols.open_frac,
            hdr_btn(SortColumn::Branch, Some(COL_BRANCH), false, cx),
        ));
    }
    if cols.show_size {
        row = row.child(size_hdr.ml(px(COL_GAP)));
    }

    row.into_any_element()
}

fn render_gh_setup_screen(
    app: &SupApp,
    _problem: GhAuthProblem,
    t: Theme,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let primary_bg = t.blue;
    let primary_hover = mix(t.blue, hex_white(), 0.10);
    let sec_bg = if t.is_dark {
        mix(t.bg, t.surface_alt, 0.42)
    } else {
        with_alpha(t.surface_alt, 0.92)
    };
    let sec_hover = if t.is_dark {
        mix(t.bg, t.surface_hover, 0.62)
    } else {
        with_alpha(t.surface_hover, 0.96)
    };

    let icon_badge = div()
        .w(px(48.0))
        .h(px(48.0))
        .flex()
        .items_center()
        .justify_center()
        .relative()
        .child(squircle_surface(
            13.0,
            if t.is_dark {
                mix(t.bg, t.surface_alt, 0.45)
            } else {
                with_alpha(t.surface_alt, 0.95)
            },
            t.border,
            None,
        ))
        .child(github_icon(24.0, t.text_bright));

    let body: AnyElement = match &app.device_auth {
        Some(DeviceAuthState::RequestingCode) => div()
            .w_full()
            .max_w(px(400.0))
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .child(icon_badge)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mt(px(4.0))
                    .child(spinner_icon("device-auth-req-spin", 14.0, t.blue))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text)
                            .child("Connecting to GitHub..."),
                    ),
            )
            .into_any_element(),

        Some(DeviceAuthState::Waiting {
            user_code,
            verification_uri,
        }) => {
            let code_for_click = user_code.clone();
            let uri_for_click = verification_uri.clone();
            let copied = app.setup_copied_cmd.as_deref() == Some(user_code.as_str());
            let code_border = if copied {
                with_alpha(t.blue, 0.65)
            } else {
                t.border
            };

            let mut code_row = div()
                .id("device-code-cells")
                .group("device-code-grp")
                .mt(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .cursor_pointer()
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.copy_setup_command(code_for_click.clone(), cx);
                }));

            for ch in user_code.chars() {
                if ch == '-' {
                    code_row = code_row.child(
                        div()
                            .w(px(14.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .w(px(8.0))
                                    .h(px(2.0))
                                    .rounded(px(1.0))
                                    .bg(t.border_strong),
                            ),
                    );
                } else {
                    code_row = code_row.child(
                        div()
                            .relative()
                            .w(px(38.0))
                            .h(px(48.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(squircle_surface(10.0, sec_bg, code_border, None))
                            .child(squircle_hover_fill("device-code-grp", 10.0, sec_hover))
                            .child(
                                div()
                                    .font_family(crate::fonts::code_font_family())
                                    .text_size(px(21.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_bright)
                                    .child(ch.to_string()),
                            ),
                    );
                }
            }

            let code_for_copy_btn = user_code.clone();
            let copy_hint = div()
                .id("device-code-copy-hint")
                .flex()
                .items_center()
                .justify_center()
                .gap_1()
                .cursor_pointer()
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.copy_setup_command(code_for_copy_btn.clone(), cx);
                }))
                .child(if copied {
                    check_icon(12.0, t.blue).into_any_element()
                } else {
                    copy_icon(12.0, t.muted).into_any_element()
                })
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(if copied {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if copied { t.blue } else { t.muted })
                        .child(if copied {
                            "Copied to clipboard"
                        } else {
                            "Click code to copy"
                        }),
                );

            div()
                .w_full()
                .max_w(px(420.0))
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .child(icon_badge)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_bright)
                                .child("Enter this code on GitHub"),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(t.muted)
                                .text_center()
                                .line_height(px(18.0))
                                .child("Paste this code at github.com/login/device to finish signing in."),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .child(code_row)
                        .child(copy_hint),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .mt(px(2.0))
                        .child(spinner_icon("device-auth-wait-spin", 12.0, t.blue))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(t.muted)
                                .child("Waiting for browser authorization..."),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .mt(px(4.0))
                        .child(
                            div()
                                .id("device-open-browser-btn")
                                .group("device-open-browser-grp")
                                .relative()
                                .h(px(34.0))
                                .px(px(14.0))
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .cursor_pointer()
                                .child(squircle_fill(
                                    9.0,
                                    primary_bg,
                                    Some(with_alpha(hex_white(), 0.18)),
                                ))
                                .child(squircle_hover_fill(
                                    "device-open-browser-grp",
                                    9.0,
                                    primary_hover,
                                ))
                                .on_click(move |_, _, _| {
                                    crate::url_handler::open_url_in_browser(&uri_for_click, true);
                                })
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(hex_white())
                                        .child("Open GitHub in Browser"),
                                )
                                .child(external_icon(12.0, with_alpha(hex_white(), 0.85))),
                        )
                        .child(
                            div()
                                .id("device-cancel-btn")
                                .group("device-cancel-grp")
                                .relative()
                                .h(px(34.0))
                                .px(px(14.0))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .child(squircle_surface(9.0, sec_bg, t.border, None))
                                .child(squircle_hover_fill("device-cancel-grp", 9.0, sec_hover))
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.cancel_github_device_login(cx);
                                }))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text)
                                        .child("Cancel"),
                                ),
                        ),
                )
                .into_any_element()
        }

        failed_or_idle => {
            let err_msg = match failed_or_idle {
                Some(DeviceAuthState::Failed(msg)) => Some(msg.clone()),
                _ => None,
            };

            div()
                .w_full()
                .max_w(px(400.0))
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .child(icon_badge)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_bright)
                                .child("Sign in to GitHub"),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(t.muted)
                                .text_center()
                                .line_height(px(18.0))
                                .child("Connect your GitHub account in your browser to view, review, and merge pull requests."),
                        ),
                )
                .when_some(err_msg, |d, msg| {
                    d.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(t.red)
                            .text_center()
                            .child(msg),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .mt(px(4.0))
                        .child(
                            div()
                                .id("setup-signin-btn")
                                .group("setup-signin-grp")
                                .relative()
                                .h(px(36.0))
                                .px(px(16.0))
                                .flex()
                                .items_center()
                                .gap_2()
                                .cursor_pointer()
                                .child(squircle_fill(
                                    9.5,
                                    primary_bg,
                                    Some(with_alpha(hex_white(), 0.18)),
                                ))
                                .child(squircle_hover_fill("setup-signin-grp", 9.5, primary_hover))
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.start_github_device_login(cx);
                                }))
                                .child(github_icon(14.5, hex_white()))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(hex_white())
                                        .child("Sign in with GitHub"),
                                ),
                        ),
                )
                .child(
                    div()
                        .id("setup-gh-retry-link")
                        .mt(px(2.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .text_color(t.muted)
                        .hover(move |s| s.text_color(t.text))
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.start_refresh(cx);
                        }))
                        .child(if app.refreshing {
                            spinner_icon("setup-gh-retry-spin", 11.0, t.muted).into_any_element()
                        } else {
                            refresh_icon(11.0, t.muted).into_any_element()
                        })
                        .child(if app.refreshing {
                            "Checking GitHub CLI..."
                        } else {
                            "Already signed in with gh? Retry (R)"
                        }),
                )
                .into_any_element()
        }
    };

    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .px(px(24.0))
        .pb(px(20.0))
        .child(body)
        .into_any_element()
}

fn hex_white() -> gpui::Rgba {
    gpui::Rgba {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    }
}

fn render_table_body(
    app: &mut SupApp,
    t: Theme,
    cols: ColumnVis,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    if let Some(err) = &app.error {
        if let Some(problem) = github::classify_gh_error(err) {
            return render_gh_setup_screen(app, problem, t, cx);
        }
        return div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .px(px(24.0))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.red)
                    .text_center()
                    .child(format!("Could not load pull requests: {err}")),
            )
            .child(
                div()
                    .id("error-retry-btn")
                    .group("error-retry-grp")
                    .relative()
                    .h(px(32.0))
                    .px(px(14.0))
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .child(squircle_surface(
                        9.0,
                        with_alpha(t.surface_alt, 0.85),
                        t.border,
                        None,
                    ))
                    .child(squircle_hover_fill(
                        "error-retry-grp",
                        9.0,
                        with_alpha(t.surface_hover, 0.95),
                    ))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.start_refresh(cx);
                    }))
                    .child(refresh_icon(12.5, t.text))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text)
                            .child("Retry"),
                    )
                    .child(div().text_size(px(11.0)).text_color(t.muted).child("R")),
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
            .child(spinner_icon("list-load-spin", 16.0, t.accent))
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
    if app.list_state.item_count() != count {
        app.list_state.reset_with_uniform_height(count, row_hint());
    }
    let list_state = app.list_state.clone();
    let hinted = (list_state.clone(), app.list_hinted_width.clone());

    // First row owns 8px top inset and last row owns 8px bottom inset (matching 8px left/right inset,
    // 100% concentric with 20px outer squircle → 12px row squircle!) so scrolling to the very bottom
    // or selecting the last row ALWAYS displays exact symmetric 8px bottom padding.
    let is_glass = crate::theme::current_material().is_glass();
    let rows = div().flex_1().w_full().overflow_hidden().child(
        list(
            list_state,
            cx.processor(move |this, ix: usize, _window, cx| {
                let pointer_active = this.pointer_active;
                let hovered = pointer_active && this.hovered_row == Some(ix);
                let total = this.filtered.len();
                if let Some(pr) = this.filtered.get(ix) {
                    let selected = this.cursor == ix;
                    let kind = this.row_kind(pr);
                    render_pr_row(
                        ix,
                        total,
                        pr,
                        kind,
                        this.merging.contains_key(&pr.key()),
                        selected,
                        hovered,
                        pointer_active,
                        is_glass,
                        t,
                        cols,
                        cx,
                    )
                } else {
                    div().into_any_element()
                }
            }),
        )
        .size_full(),
    );
    keep_row_hints(rows, hinted.0, hinted.1, row_hint()).into_any_element()
}

/// Height of a row not measured yet. In glass the first and last are 4px taller.
pub(super) fn row_hint() -> gpui::Pixels {
    px(if crate::theme::current_material().is_glass() {
        40.0
    } else {
        38.0
    })
}

#[allow(clippy::too_many_arguments)]
fn render_pr_row(
    ix: usize,
    total: usize,
    pr: &PR,
    kind: StatusKind,
    merging: bool,
    selected: bool,
    hovered: bool,
    pointer_active: bool,
    is_glass: bool,
    t: Theme,
    cols: ColumnVis,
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
        .size_full()
        // Apple continuous 12px squircle clipped strictly inside the 20px outer card squircle
        // so scrolled rows never poke out past the top/bottom curved corners.
        .when(is_glass, |s| s.px_4().rounded(px(12.0)))
        .when(!is_glass, |s| s.px_6().border_b_1().border_color(t.divider))
        .flex()
        .flex_row()
        .items_center()
        .cursor_pointer()
        .when(selected && !is_glass, |s| s.bg(t.row_selected))
        .when(!selected, |s| s.bg(TRANSPARENT))
        .when(selected && is_glass, |s| {
            s.child(squircle_surface_clipped(
                12.0,
                18.0,
                t.row_selected_fill(),
                t.row_selected_border(),
                Some(t.row_top_highlight()),
            ))
        })
        .when(!selected && hovered && is_glass, |s| {
            s.child(squircle_surface_clipped(
                12.0,
                18.0,
                t.row_hover_bg(),
                TRANSPARENT,
                None,
            ))
        })
        .when(!selected && pointer_active && !is_glass, |s| {
            s.hover(move |h| h.bg(t.row_hover_bg()))
        })
        .on_hover(cx.listener(move |this, is_hovered: &bool, _window, cx| {
            if *is_hovered {
                if this.hovered_row != Some(ix) {
                    this.hovered_row = Some(ix);
                    cx.notify();
                }
            } else if this.hovered_row == Some(ix) {
                this.hovered_row = None;
                cx.notify();
            }
        }))
        .on_click(
            cx.listener(move |this, event: &gpui::ClickEvent, _window, cx| {
                let was_selected = this.cursor == ix;
                this.select_row(ix, cx);
                if was_selected || event.click_count() >= 2 {
                    this.open_selected_pr(false, cx);
                }
            }),
        )
        // Pure typographic status label — identical weight in selected & unselected rows
        .child(
            div()
                .w(px(COL_STATUS))
                .flex_none()
                .text_size(px(12.5))
                .line_height(px(20.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(status_fg)
                .flex()
                .items_center()
                .gap_1p5()
                .child(kind.label())
                .when(merging, |s| {
                    s.child(spinner_icon(
                        format!("row-merge-spin-{ix}"),
                        11.0,
                        status_fg,
                    ))
                }),
        )
        // Repository
        .child(
            div()
                .ml(px(COL_GAP))
                .w(px(COL_REPO))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.5))
                .line_height(px(20.0))
                .font_weight(FontWeight::NORMAL)
                .text_color(if selected { t.text_secondary } else { t.muted })
                .child(pr.repository.name.clone()),
        )
        // PR number (directly left of title, tabular UI numerals for exact baseline lock)
        .child(
            div()
                .ml(px(COL_GAP))
                .w(px(COL_NUM))
                .flex_none()
                .flex()
                .justify_end()
                .text_size(px(12.5))
                .line_height(px(20.0))
                .font_features(tabular_nums())
                .text_color(if selected { t.text_secondary } else { t.faint })
                .child(format!("#{}", pr.number)),
        )
        // Title (primary typographic anchor — identical weight on selection so text never shifts)
        .child(
            div()
                .ml(px(COL_GAP))
                .flex_1()
                .min_w(px(120.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(13.5))
                .line_height(px(20.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(title_color)
                .child(pr.title.clone()),
        );

    if cols.keep_author {
        row = row.child(
            div()
                .ml(px(COL_GAP))
                .w(px(COL_AUTHOR))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.5))
                .line_height(px(20.0))
                .text_color(if selected { t.text_secondary } else { t.muted })
                .child(pr.author_login().to_string()),
        );
    } else if cols.full_author && cols.open_frac > 0.002 {
        row = row.child(fade_slot(
            COL_AUTHOR,
            cols.open_frac,
            div()
                .w(px(COL_AUTHOR))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.5))
                .line_height(px(20.0))
                .text_color(if selected { t.text_secondary } else { t.muted })
                .child(pr.author_login().to_string()),
        ));
    }

    if cols.full_reviewer && cols.open_frac > 0.002 {
        row = row.child(fade_slot(
            COL_REVIEWER,
            cols.open_frac,
            div()
                .w(px(COL_REVIEWER))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.5))
                .line_height(px(20.0))
                .text_color(if reviewer.is_empty() {
                    t.faint
                } else if selected {
                    t.text_secondary
                } else {
                    t.muted
                })
                .child(reviewer),
        ));
    }

    if cols.full_branch && cols.open_frac > 0.002 {
        row = row.child(fade_slot(
            COL_BRANCH,
            cols.open_frac,
            div()
                .w(px(COL_BRANCH))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(11.5))
                .line_height(px(20.0))
                .font_family(crate::fonts::code_font_family())
                .text_color(if selected { t.muted } else { t.faint })
                .child(pr.head_ref_name.clone()),
        ));
    }

    // +/- stats (separate fixed-width right-aligned tabular columns matching row baseline)
    let stats_el = if pr.partial {
        div()
            .w(px(COL_SIZE))
            .flex_none()
            .flex()
            .justify_end()
            .text_size(px(12.5))
            .line_height(px(20.0))
            .font_features(tabular_nums())
            .text_color(t.faint)
            .child("—")
    } else {
        let add_txt = if pr.additions == 0 {
            "0".to_string()
        } else {
            format!("+{}", pr.additions)
        };
        let del_txt = if pr.deletions == 0 {
            "0".to_string()
        } else {
            format!("−{}", pr.deletions)
        };
        let add_col = if is_draft || pr.additions == 0 {
            t.faint
        } else if selected {
            t.green_bright
        } else {
            mix(t.green_bright, t.muted, 0.22)
        };
        let del_col = if is_draft || pr.deletions == 0 {
            t.faint
        } else if selected {
            t.red_bright
        } else {
            mix(t.red_bright, t.muted, 0.22)
        };
        div()
            .w(px(COL_SIZE))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(6.0))
            .text_size(px(12.0))
            .line_height(px(20.0))
            .font_features(tabular_nums())
            .font_weight(FontWeight::NORMAL)
            .child(
                div()
                    .w(px(48.0))
                    .flex()
                    .justify_end()
                    .text_color(add_col)
                    .child(add_txt),
            )
            .child(
                div()
                    .w(px(44.0))
                    .flex()
                    .justify_end()
                    .text_color(del_col)
                    .child(del_txt),
            )
    };
    if cols.show_size {
        row = row.child(stats_el.ml(px(COL_GAP)));
    }

    // Outer scroll container is inset 2px inside the 2px double-hairline glass bevel;
    // +6px row inset gives exact 8px concentric padding on all 4 sides (20px - 8px = 12px)!
    let pt = if ix == 0 { 6.0 } else { 2.0 };
    let pb = if ix + 1 == total { 6.0 } else { 2.0 };
    div()
        .w_full()
        .h(if is_glass {
            px(36.0 + pt + pb)
        } else {
            px(38.0)
        })
        .when(is_glass, |s| s.px(px(6.0)).pt(px(pt)).pb(px(pb)))
        .child(row)
        .into_any_element()
}

fn render_footer(app: &SupApp, t: Theme, cx: &mut Context<SupApp>) -> AnyElement {
    let total = app.prs.len();
    let shown = app.filtered.len();
    let count_text = if shown != total {
        format!("{shown} / {total} PRs")
    } else if total == 1 {
        "1 PR".to_string()
    } else {
        format!("{total} PRs")
    };

    let org_label = if app.demo_mode {
        "kestrel-labs, kestrel-infra · demo".to_string()
    } else if app.mine_mode {
        format!("@{}", app.current_user)
    } else if !app.orgs.is_empty() {
        app.orgs.join(", ")
    } else {
        String::new()
    };

    let is_glass = crate::theme::current_material().is_glass();

    let mut meta = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .opacity(0.74)
        .child(
            div()
                .text_size(px(11.5))
                .text_color(t.muted)
                .child(count_text),
        );

    if !org_label.is_empty() {
        meta = meta
            .child(div().text_size(px(11.5)).text_color(t.faint).child("·"))
            .child(
                div()
                    .max_w(px(280.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(11.5))
                    .text_color(t.faint)
                    .child(org_label),
            );
    }

    let sort_desc = if app.sort.reverse {
        format!("Sorted by {} ↑", app.sort.by.name())
    } else {
        format!("Sorted by {}", app.sort.by.name())
    };
    meta = meta
        .child(div().text_size(px(11.5)).text_color(t.faint).child("·"))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(t.faint)
                .child(sort_desc),
        );

    let mut left = div()
        .when(is_glass, |s| s.pl(px(8.0)))
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .child(meta);

    if let Some(status) = &app.action_status {
        let is_err = status.starts_with("Error");
        left = left
            .child(div().text_size(px(11.0)).text_color(t.faint).child("·"))
            .when(super::pr_view::in_progress(status), |s| {
                s.child(spinner_icon("list-ftr-status-spin", 12.0, t.blue))
            })
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if is_err { t.red_bright } else { t.blue })
                    .child(status.clone()),
            );
    } else if app.refreshing {
        left = left.child(
            div()
                .ml_0p5()
                .child(spinner_icon("list-ftr-spin", 13.0, t.amber)),
        );
    } else if app.warm_in_flight > 0 && app.warm_total > 0 {
        left = left.child(
            div()
                .ml_0p5()
                .flex()
                .items_center()
                .gap_1p5()
                .child(spinner_icon("list-warm-spin", 12.0, t.muted))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_family(crate::fonts::code_font_family())
                        .text_color(t.faint)
                        .child(format!(
                            "{}/{}",
                            app.warm_done.min(app.warm_total),
                            app.warm_total
                        )),
                ),
        );
    }

    // Refined Apple-style etched glass micro-keycaps + quiet clickable footer hints
    let hint = |id: &'static str, desc: &'static str, k: &'static str| {
        div()
            .id(id)
            .cursor_pointer()
            .px_1p5()
            .py_0p5()
            .rounded_md()
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_color(t.faint)
            .hover(move |s| s.bg(t.surface_hover).text_color(t.text_secondary))
            .child(div().text_size(px(11.5)).line_height(px(14.0)).child(desc))
            .child(
                div()
                    .relative()
                    .h(px(17.0))
                    .min_w(px(17.0))
                    .px(px(4.5))
                    .rounded(px(5.0))
                    .shadow(t.keycap_shadow())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(squircle_surface(
                        5.0,
                        t.keycap_fill(),
                        t.keycap_border(),
                        None,
                    ))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .line_height(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.muted)
                            .child(k),
                    ),
            )
    };

    let update_pill: Option<AnyElement> = if app.update_modal.is_some() {
        None
    } else if let Some(progress_lbl) = &app.update_progress_label {
        let lbl = progress_lbl.clone();
        Some(
            div()
                .id("ftr-update-progress")
                .cursor_pointer()
                .px_1p5()
                .py_0p5()
                .rounded_md()
                .flex()
                .items_center()
                .gap(px(5.5))
                .text_color(t.text_secondary)
                .hover(move |s| s.bg(t.surface_hover).text_color(t.text_bright))
                .active(|s| s.opacity(0.78))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reopen_active_update_modal(cx);
                }))
                .child(div().size(px(6.0)).rounded_full().bg(t.accent))
                .child(
                    div()
                        .text_size(px(11.5))
                        .line_height(px(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(lbl),
                )
                .into_any_element(),
        )
    } else if let Some(rel) = app
        .available_update
        .as_ref()
        .filter(|_| !app.update_dismissed)
    {
        let ver = rel.version.clone();
        Some(
            div()
                .id("ftr-update-pill")
                .flex()
                .items_center()
                .gap(px(2.0))
                .child(
                    div()
                        .id("ftr-update-details")
                        .cursor_pointer()
                        .px_1p5()
                        .py_0p5()
                        .rounded_md()
                        .flex()
                        .items_center()
                        .gap(px(5.5))
                        .text_color(t.text_secondary)
                        .hover(move |s| s.bg(t.surface_hover).text_color(t.text_bright))
                        .active(|s| s.opacity(0.78))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_update_modal_for_available(cx);
                        }))
                        .child(div().size(px(6.0)).rounded_full().bg(t.accent))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .line_height(px(14.0))
                                .child(format!("Update {ver}")),
                        ),
                )
                .child(
                    div()
                        .id("ftr-update-dismiss")
                        .cursor_pointer()
                        .size(px(15.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(move |s| s.bg(t.surface_hover))
                        .active(|s| s.opacity(0.72))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.dismiss_available_update(cx);
                        }))
                        .child(x_icon(8.0, t.faint)),
                )
                .into_any_element(),
        )
    } else {
        None
    };

    let right = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2p5()
        .when_some(update_pill, |s, el| s.child(el))
        .child(
            div()
                .id("ftr-feedback")
                .cursor_pointer()
                .px_1p5()
                .py_0p5()
                .rounded_md()
                .flex()
                .items_center()
                .gap(px(4.5))
                .text_color(t.faint)
                .hover(move |s| s.bg(t.surface_hover).text_color(t.text_secondary))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_feedback_modal(cx);
                }))
                .child(comment_icon(11.0, t.faint))
                .child(
                    div()
                        .text_size(px(11.5))
                        .line_height(px(14.0))
                        .child("Feedback"),
                ),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(t.border_strong)
                .child("·"),
        )
        .child(
            hint("ftr-commands", "Commands", "⌘K").on_click(cx.listener(|this, _, _, cx| {
                this.open_palette(cx);
            })),
        )
        .child(
            hint("ftr-preview", "Preview", "Space").on_click(cx.listener(|this, _, _, cx| {
                this.toggle_preview(cx);
            })),
        )
        .child(
            hint("ftr-shortcuts", "Shortcuts", "?").on_click(cx.listener(|this, _, _, cx| {
                this.help_mode = !this.help_mode;
                this.help_input.clear();
                this.help_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
                cx.notify();
            })),
        );

    div()
        .w_full()
        .h(px(32.0))
        .px(if is_glass { px(16.0) } else { px(24.0) })
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .bg(t.footer_bg())
        .when(!is_glass, |s| s.border_t_1().border_color(t.border))
        .child(left)
        .child(right)
        .into_any_element()
}

pub fn render_help_overlay(app: &SupApp, cx: &mut Context<SupApp>) -> AnyElement {
    let t = current_theme();
    let animate = !crate::theme::is_screenshot_mode();

    // (Section title, &[(Action label, Display shortcut, extra search keywords)])
    const SECTIONS: &[(&str, &[(&str, &str, &str)])] = &[
        (
            "Navigation",
            &[
                ("Move Down", "j / ↓", "down next arrow"),
                ("Move Up", "k / ↑", "up prev arrow"),
                ("Jump to Top", "g", "first top"),
                ("Jump to Bottom", "G", "last end bottom"),
                ("Open Pull Request", "↩ / v", "enter open view detail"),
                ("Open Diff", "d", "files changed patch"),
                ("Toggle Split Preview", "Space", "preview pane drawer"),
            ],
        ),
        (
            "Actions",
            &[
                ("Command Palette", "⌘K", "cmd+k commands palette"),
                ("Merge Pull Request", "m", "squash rebase merge"),
                ("Approve Pull Request", "a", "approve lgtm review"),
                ("Comment on Pull Request", "c", "comment review"),
                ("Open in Browser", "o", "github web url"),
                ("Open in Terminal or Agent", "e", "rex herdr t3 code claude"),
                ("Open All in Browser", "O", "github web all"),
                ("Copy Pull Request Link", "y / c", "clipboard copy url"),
                ("Refresh List", "R / ⌘R", "cmd+r reload sync"),
            ],
        ),
        (
            "Filter & Sort",
            &[
                (
                    "Search Pull Requests",
                    "/",
                    "filter search find #repo @reviewer",
                ),
                (
                    "Cycle Status Filter",
                    "s / S",
                    "status approved draft review",
                ),
                ("Cycle Repository Filter", "p / P", "repo project"),
                ("My Pull Requests", "a", "mine author"),
                ("Review Requests", "r", "reviews assigned"),
                ("Clear Filters / Back", "Esc", "escape reset clear"),
            ],
        ),
        (
            "App & Appearance",
            &[
                ("Switch Theme", "t", "theme dark light color"),
                ("Shortcuts", "?", "help keys keyboard"),
                ("Hide Sup", "⌘H", "cmd+h hide"),
                ("Hide Others", "⌥⌘H", "alt+cmd+h hide others"),
                ("Quit Sup", "⌘Q", "cmd+q quit exit"),
            ],
        ),
    ];

    let query = app.help_input.as_str().trim().to_lowercase();
    let mut sections_col = div().flex().flex_col().gap_5();
    let mut matched_any = false;

    for (sec_title, items) in SECTIONS {
        let filtered: Vec<&(&str, &str, &str)> = items
            .iter()
            .filter(|(label, key, kw)| {
                if query.is_empty() {
                    return true;
                }
                let hay = format!(
                    "{} {} {} {}",
                    sec_title.to_lowercase(),
                    label.to_lowercase(),
                    key.to_lowercase(),
                    kw.to_lowercase()
                );
                query.split_whitespace().all(|tok| hay.contains(tok))
            })
            .collect();

        if filtered.is_empty() {
            continue;
        }
        matched_any = true;

        let card_fill = if t.is_dark {
            crate::theme::with_alpha(crate::theme::hex(0xffffff), 0.065)
        } else {
            crate::theme::with_alpha(crate::theme::hex(0xffffff), 0.82)
        };
        let card_border = if t.is_dark {
            crate::theme::with_alpha(crate::theme::hex(0xffffff), 0.06)
        } else {
            crate::theme::with_alpha(crate::theme::hex(0x000000), 0.06)
        };

        let mut group_card = div()
            .relative()
            .w_full()
            .rounded(px(16.0))
            .flex()
            .flex_col()
            .child(squircle_surface(16.0, card_fill, card_border, None));

        for (i, (label, key, _)) in filtered.iter().enumerate() {
            if i > 0 {
                group_card = group_card.child(div().mx(px(16.0)).h(px(1.0)).bg(t.divider));
            }
            group_card = group_card.child(
                div()
                    .w_full()
                    .h(px(42.0))
                    .pl(px(16.0))
                    .pr(px(8.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(t.text_bright)
                            .child(*label),
                    )
                    .child(
                        div()
                            .relative()
                            .w(px(88.0))
                            .h(px(26.0))
                            .px_2p5()
                            .rounded(px(8.0))
                            .shadow(t.keycap_shadow())
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(squircle_surface(
                                8.0,
                                t.keycap_fill(),
                                t.keycap_border(),
                                None,
                            ))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .line_height(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_bright)
                                    .child(*key),
                            ),
                    ),
            );
        }

        sections_col = sections_col.child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .px(px(4.0))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.muted)
                        .child(*sec_title),
                )
                .child(group_card),
        );
    }

    if !matched_any {
        sections_col = sections_col.child(
            div()
                .py_10()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(t.muted)
                .child(format!(
                    "No shortcuts match \"{}\"",
                    app.help_input.as_str().trim()
                )),
        );
    }

    // Native macOS modal grammar: symmetric 16px outer inset on all 4 sides,
    // 24px continuous squircle shell, 16px continuous SettingsCards, 8px concentric keycaps.
    let card = div()
        .id("help-card")
        .relative()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .w(px(520.0))
        .h(px(580.0))
        .rounded(px(24.0))
        .shadow(t.modal_shadow())
        .flex()
        .flex_col()
        .child(squircle_surface(
            24.0,
            t.modal_surface,
            t.border_strong,
            Some(t.pane_top_highlight()),
        ))
        // Header: symmetric 16px left/right/top padding
        .child(
            div()
                .px(px(16.0))
                .pt(px(16.0))
                .pb(px(12.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .px(px(4.0))
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_bright)
                        .child("Shortcuts"),
                )
                .child(
                    div()
                        .id("help-close-btn")
                        .cursor_pointer()
                        .size(px(24.0))
                        .rounded_full()
                        .bg(t.chrome_surface())
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(move |s| s.bg(t.surface_hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.help_mode = false;
                            this.help_input.clear();
                            cx.notify();
                        }))
                        .child(x_icon(10.5, t.muted)),
                ),
        )
        // Filter capsule aligned cleanly on the exact 16px rail
        .child(
            div().px(px(16.0)).pb(px(14.0)).child(
                div()
                    .relative()
                    .w_full()
                    .h(px(34.0))
                    .px_3p5()
                    .cursor(gpui::CursorStyle::IBeam)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(squircle_surface(17.0, t.chrome_surface(), t.border, None))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .flex_1()
                            .child(search_icon(13.0, t.muted))
                            .child(render_single_line_input(
                                &app.help_input,
                                "help-filter-caret",
                                "Filter shortcuts…",
                                px(13.0),
                                14.5,
                                t.text_bright,
                                t.faint,
                                t.accent,
                            )),
                    )
                    .when(!app.help_input.is_empty(), |s| {
                        s.child(
                            div()
                                .relative()
                                .id("help-clear-query")
                                .cursor_pointer()
                                .size(px(20.0))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(move |h| h.bg(t.pill_active_bg()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.help_input.clear();
                                    cx.notify();
                                }))
                                .child(x_icon(10.0, t.text_secondary)),
                        )
                    }),
            ),
        )
        // Scrollable grouped SettingsCards with symmetric 16px left/right/bottom inset inside scroll content
        .child(
            div()
                .id("help-scroll-body")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .track_scroll(&app.help_scroll)
                .child(sections_col.px(px(16.0)).pb(px(16.0))),
        );

    div()
        .id("help-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .bg(t.modal_backdrop())
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(|this, _, _, cx| {
            this.help_mode = false;
            this.help_input.clear();
            cx.notify();
        }))
        .child(if animate {
            card.with_spring(
                "help-modal-pop",
                SpringAnimation::new(SpringConfig::new(460.0, 32.0, 1.0))
                    .to(1.0_f32)
                    .from(0.0_f32)
                    .with_epsilon(0.005),
                |this, p| {
                    let prog = p.clamp(0.0, 1.0);
                    this.mt(px((1.0 - prog) * 10.0)).opacity(prog)
                },
            )
            .into_any_element()
        } else {
            card.into_any_element()
        })
        .into_any_element()
}

#[cfg(test)]
mod preview_width_tests {
    use super::preview_width;

    #[test]
    fn dragged_width_stays_between_its_limits() {
        // Default window, glass panes: 1360 wide, 1340 inside the margins.
        let w = |dragged| preview_width(1360.0, 1340.0, 10.0, dragged);
        assert!((w(None) - 571.2).abs() < 0.01);
        assert_eq!(w(Some(500.0)), 500.0);
        assert_eq!(w(Some(50.0)), 360.0);
        assert_eq!(w(Some(-200.0)), 360.0);
        assert_eq!(w(Some(5000.0)), 690.0);
    }

    #[test]
    fn narrow_windows_keep_the_default_as_the_maximum() {
        for win_w in [200.0, 480.0, 700.0, 900.0] {
            let inner = f32::max(win_w - 20.0, 460.0);
            let default = preview_width(win_w, inner, 10.0, None);
            assert_eq!(preview_width(win_w, inner, 10.0, Some(5000.0)), default);
            assert_eq!(preview_width(win_w, inner, 10.0, Some(0.0)), 360.0);
        }
    }
}
