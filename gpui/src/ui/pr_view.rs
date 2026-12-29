//! PR detail view: header, tabs (Conversation, Files changed, Commits, Checks),
//! inline images, image lightbox gallery, right sidebar, merge readiness card, and split preview.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Local, Utc};
use gpui::{
    AnimationExt, AnyElement, Context, FontStyle, FontWeight, HighlightStyle, InteractiveElement,
    IntoElement, ObjectFit, ParentElement, ScrollHandle, SharedString, SpringAnimation,
    SpringConfig, Styled, StyledText, UnderlineStyle, Window, WindowControlArea, div, img,
    prelude::*, px, relative,
};

use crate::assets::{
    arrow_left_icon, check_icon, chevron_down_icon, comment_icon, draft_icon, expand_icon,
    github_icon, spinner_icon, sup_logo_embossed, terminal_icon, x_icon,
};
use crate::diffparse::DiffFile;
use crate::images::{ImageEntry, find_images, is_bot_action_image, is_inline_badge_image};
use crate::markdown::{
    InlineSpan, MdBlock, MdTable, TableAlign, parse_inline_cached, parse_markdown_cached,
};
use crate::model::{
    CheckContext, PR, PrCommit, PrDetail, ReviewThread, StatusKind, get_requested_reviewer_names,
    login, status_kind,
};
use crate::open_in::OpenIn;
use crate::theme::{current_theme, label_colors};
use crate::ui::SupApp;
use crate::ui::diff_view::{DiffViewState, render_diff_tab};
use crate::ui::modals::{ALL_MERGE_METHODS, MergeMethod, allowed_merge_methods};
use crate::ui::squircle::{
    native_pane_glass, squircle_border, squircle_fill, squircle_hover_fill, squircle_surface,
};
use crate::ui::sticky::sticky;
use crate::ui::text_input::{FieldStyle, InputId, TextInputState, text_field};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PrTab {
    Conversation = 0,
    Files = 1,
    Commits = 2,
    Checks = 3,
}

impl PrTab {
    pub const ALL: [PrTab; 4] = [
        PrTab::Conversation,
        PrTab::Files,
        PrTab::Commits,
        PrTab::Checks,
    ];

    pub fn next(self) -> Self {
        match self {
            PrTab::Conversation => PrTab::Files,
            PrTab::Files => PrTab::Commits,
            PrTab::Commits => PrTab::Checks,
            PrTab::Checks => PrTab::Conversation,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            PrTab::Conversation => PrTab::Checks,
            PrTab::Files => PrTab::Conversation,
            PrTab::Commits => PrTab::Files,
            PrTab::Checks => PrTab::Commits,
        }
    }

    pub fn from_digit(d: char) -> Option<Self> {
        match d {
            '1' => Some(PrTab::Conversation),
            '2' => Some(PrTab::Files),
            '3' => Some(PrTab::Commits),
            '4' => Some(PrTab::Checks),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PrTab::Conversation => "Conversation",
            PrTab::Files => "Files changed",
            PrTab::Commits => "Commits",
            PrTab::Checks => "Checks",
        }
    }
}

#[derive(Clone, Debug)]
pub struct DetailSearch {
    pub typing: bool,
    pub input: TextInputState,
    #[allow(dead_code)]
    pub match_index: usize,
}

#[derive(Clone, Debug)]
pub struct GalleryState {
    pub images: Vec<(String, String)>, // (key, alt)
    pub index: usize,
}

pub struct PrDetailViewState {
    pub pr: PR,
    pub detail: Option<std::sync::Arc<PrDetail>>,
    pub loading: bool,
    pub err: Option<String>,
    pub tab: PrTab,
    pub diff: DiffViewState,
    pub conv_scroll: ScrollHandle,
    pub conv_heights: super::lazy::SharedHeights,
    pub commits_scroll: ScrollHandle,
    pub checks_scroll: ScrollHandle,
    pub search: Option<DetailSearch>,
    /// Review thread whose reply field was clicked.
    pub reply_focus: Option<String>,
    pub gallery: Option<GalleryState>,
    pub merge_menu_open: bool,
    pub preferred_merge_method: Option<&'static str>,
}

impl PrDetailViewState {
    pub fn new(
        pr: PR,
        detail: Option<std::sync::Arc<PrDetail>>,
        loading: bool,
        files: Option<std::sync::Arc<Vec<DiffFile>>>,
        diff_loading: bool,
        tab: PrTab,
    ) -> Self {
        let mut diff = DiffViewState::new(files, diff_loading);
        if tab == PrTab::Files && !diff.files.is_empty() {
            diff.rebuild_rows(detail.as_deref(), true);
        }
        Self {
            pr,
            detail,
            loading,
            err: None,
            tab,
            diff,
            conv_scroll: ScrollHandle::new(),
            conv_heights: Default::default(),
            commits_scroll: ScrollHandle::new(),
            checks_scroll: ScrollHandle::new(),
            search: None,
            reply_focus: None,
            gallery: None,
            merge_menu_open: false,
            preferred_merge_method: None,
        }
    }

    pub fn active_scroll(&self) -> &ScrollHandle {
        match self.tab {
            PrTab::Conversation | PrTab::Files => &self.conv_scroll,
            PrTab::Commits => &self.commits_scroll,
            PrTab::Checks => &self.checks_scroll,
        }
    }

    pub fn scroll_by(&self, dy: f32) {
        let handle = self.active_scroll();
        let cur = handle.offset();
        let next_y = (cur.y.as_f32() - dy).min(0.0);
        handle.set_offset(gpui::point(cur.x, px(next_y)));
    }

    pub fn scroll_top(&self) {
        self.active_scroll()
            .set_offset(gpui::point(px(0.0), px(0.0)));
    }

    pub fn scroll_bottom(&self) {
        let handle = self.active_scroll();
        let mut max_y = handle.max_offset().y.as_f32();
        if self.tab == PrTab::Conversation {
            // Not every card has been measured; build them all and let layout clamp.
            self.conv_heights.borrow_mut().measure_all = true;
            max_y = 1e7;
        }
        handle.set_offset(gpui::point(px(0.0), px(-max_y)));
    }
}

pub fn rel_time(t: Option<DateTime<Utc>>) -> String {
    let Some(t) = t else {
        return String::new();
    };
    let d = Utc::now().signed_duration_since(t);
    if d.num_seconds() < 60 {
        "just now".to_string()
    } else if d.num_minutes() < 60 {
        format!("{}m ago", d.num_minutes())
    } else if d.num_hours() < 24 {
        format!("{}h ago", d.num_hours())
    } else if d.num_days() < 30 {
        format!("{}d ago", d.num_days())
    } else {
        t.with_timezone(&Local).format("%b %-d, %Y").to_string()
    }
}

/// GitHub's `.container-xl` max width — keeps PR Conversation, header, tabs, Commits, and Checks
/// comfortably centered on wide/ultrawide monitors with zero dead void between prose and sidebar,
/// while the Files changed diff tab expands full-bleed across the entire viewport.
const PR_CONTAINER_MAX_W: f32 = 1280.0;
const SIDEBAR_W: f32 = 280.0;

pub struct PrDetailParts {
    pub top_bar: AnyElement,
    pub pane_inner: AnyElement,
    pub footer: AnyElement,
    pub merge_menu: Option<AnyElement>,
    pub gallery: Option<AnyElement>,
}

pub fn render_pr_detail_parts(
    app: &mut SupApp,
    window: &mut Window,
    cx: &mut Context<SupApp>,
) -> Option<PrDetailParts> {
    let view = app.detail.as_ref()?;

    let pr = view.pr.clone();
    let detail = view.detail.clone();
    let loading = view.loading;
    let err = view.err.clone();
    let tab = view.tab;
    let search = view.search.clone();
    let files_arc = view.diff.files.clone();
    let merge_menu_open = view.merge_menu_open;
    let preferred_merge_method = view.preferred_merge_method;
    let win_w = window.viewport_size().width.as_f32();
    let show_sidebar = win_w >= 1020.0;

    let body = match tab {
        PrTab::Conversation => render_conversation_tab(
            app,
            &pr,
            detail.as_deref(),
            loading,
            err.as_deref(),
            show_sidebar,
            false,
            window.viewport_size(),
            cx,
        ),
        PrTab::Files => render_diff_tab(app, window, cx),
        PrTab::Commits => render_commits_tab(app, detail.as_deref(), loading, err.as_deref(), cx),
        PrTab::Checks => {
            render_checks_tab(app, &pr, detail.as_deref(), loading, err.as_deref(), cx)
        }
    };

    let is_glass = crate::theme::current_material().is_glass();
    let merging = app.merging.contains_key(&pr.key());
    let (pr_top_bar, pr_title_block) = render_pr_header(
        &pr,
        detail.as_deref(),
        &files_arc,
        loading,
        preferred_merge_method,
        merge_menu_open,
        merging,
        cx,
    );
    let pane_inner = div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .when(is_glass, |s| {
            s.m(px(2.0)).rounded(px(18.0)).overflow_hidden()
        })
        .when(!is_glass, |s| s.w_full())
        .child(pr_title_block)
        .child(render_tab_bar(
            &pr,
            detail.as_deref(),
            tab,
            search.as_ref(),
            cx,
        ))
        .child(body)
        .into_any_element();

    let footer = render_pr_footer(app, tab, search.as_ref());
    let merge_menu = if merge_menu_open {
        Some(render_merge_dropdown_overlay(
            &pr,
            detail.as_deref(),
            preferred_merge_method,
            cx,
        ))
    } else {
        None
    };
    let gallery = app
        .detail
        .as_ref()
        .and_then(|v| v.gallery.clone())
        .map(|g| render_gallery_modal(app, &g, cx));

    Some(PrDetailParts {
        top_bar: pr_top_bar,
        pane_inner,
        footer,
        merge_menu,
        gallery,
    })
}

pub fn render_pr_view(
    app: &mut SupApp,
    window: &mut Window,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let Some(parts) = render_pr_detail_parts(app, window, cx) else {
        return div().into_any_element();
    };

    let t = current_theme();
    let is_glass = crate::theme::current_material().is_glass();
    let native_pane = crate::macos_app::has_native_pane_glass();
    let content_pane = div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .when(is_glass, |s| {
            s.mx_2p5()
                .rounded(px(20.0))
                .shadow(t.pane_drop_shadow())
                .when(native_pane, |p| p.child(native_pane_glass(0, 1, 20.0, 1.0)))
                .when(!native_pane, |p| {
                    p.child(squircle_fill(20.0, t.pane_bg(), t.pane_top_sheen()))
                })
        })
        .child(parts.pane_inner)
        .when(is_glass && !native_pane, |s| {
            s.child(squircle_border(
                20.0,
                Some(t.pane_outer_groove()),
                t.pane_border(),
                Some(t.pane_top_highlight()),
            ))
        });

    let mut page = div()
        .size_full()
        .relative()
        .flex()
        .flex_col()
        .bg(t.window_bg())
        .text_color(t.text)
        .child(parts.top_bar)
        .child(content_pane)
        .child(parts.footer);

    if let Some(menu) = parts.merge_menu {
        page = page.child(menu);
    }
    if let Some(gal) = parts.gallery {
        page = page.child(gal);
    }

    page.into_any_element()
}

/// Renders the right-hand preview inspector drawer beside the stable PR table.
pub fn render_preview_pane(
    app: &mut SupApp,
    window: &mut Window,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let t = current_theme();
    let Some(pr) = app.current_pr() else {
        return div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(t.muted)
            .child("Select a pull request to preview")
            .into_any_element();
    };

    let key = pr.key();
    let detail = app.detail_cache.get(&key).cloned();
    let loading = detail.is_none();
    let kind = app.row_kind(&pr);
    let status_fg = t.status_color(kind);

    div()
        .id("preview-pane")
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .px_6()
                .pt_4()
                .pb_2()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_xs()
                                .child(
                                    div()
                                        .flex_none()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(status_fg)
                                        .child(kind.label()),
                                )
                                .child(div().flex_none().text_color(t.faint).child("·"))
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_color(t.muted)
                                        .child(format!(
                                            "{} #{} · {}",
                                            pr.slug(),
                                            pr.number,
                                            pr.author_login()
                                        )),
                                ),
                        )
                        .child({
                            let preview_title = pr.title.clone();
                            div()
                                .id("preview-pr-title")
                                .cursor_pointer()
                                .rounded(px(5.0))
                                .text_size(px(14.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_bright)
                                .hover(move |s| s.text_color(t.accent))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_pr_title(preview_title.clone(), cx);
                                }))
                                .child(pr.title.clone())
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .flex_none()
                        .child(
                            div()
                                .id("open-full-pr")
                                .group("open-full-pr-grp")
                                .relative()
                                .cursor_pointer()
                                .h(px(28.0))
                                .px_3p5()
                                .rounded(px(9.0))
                                .shadow(t.pill_shadow())
                                .flex()
                                .items_center()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_bright)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_selected_pr(false, cx);
                                }))
                                .child(squircle_surface(
                                    14.0,
                                    t.control_bg(),
                                    t.border_strong,
                                    None,
                                ))
                                .child(squircle_hover_fill(
                                    "open-full-pr-grp",
                                    14.0,
                                    t.surface_hover,
                                ))
                                .child("Open"),
                        )
                        .child(
                            div()
                                .id("close-preview-btn")
                                .cursor_pointer()
                                .size(px(28.0))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(move |s| s.bg(t.surface_hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_preview(false, cx);
                                }))
                                .child(x_icon(13.0, t.muted)),
                        ),
                ),
        )
        .child(render_conversation_tab(
            app,
            &pr,
            detail.as_deref(),
            loading,
            None,
            false,
            true,
            window.viewport_size(),
            cx,
        ))
        .into_any_element()
}

fn resolve_merge_method(detail: Option<&PrDetail>, preferred: Option<&'static str>) -> MergeMethod {
    let allowed = detail
        .map(allowed_merge_methods)
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| ALL_MERGE_METHODS.to_vec());
    let want = preferred.or_else(|| {
        detail
            .map(|d| d.repository.viewer_default_merge_method.as_str())
            .filter(|s| !s.is_empty())
    });
    if let Some(id) = want
        && let Some(m) = allowed.iter().copied().find(|m| m.id == id)
    {
        return m;
    }
    allowed.into_iter().next().unwrap_or(ALL_MERGE_METHODS[0])
}

fn merge_method_description(id: &str) -> &'static str {
    match id {
        "SQUASH" => "Combine all commits into one commit on the base branch",
        "MERGE" => "All commits will be added via a merge commit",
        "REBASE" => "Rebase and add all commits onto the base branch",
        _ => "",
    }
}

fn render_merge_dropdown_overlay(
    pr: &PR,
    detail: Option<&PrDetail>,
    preferred: Option<&'static str>,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let t = current_theme();
    let active = resolve_merge_method(detail, preferred);
    let methods = detail
        .map(allowed_merge_methods)
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| ALL_MERGE_METHODS.to_vec());
    let is_draft = detail.map(|d| d.is_draft).unwrap_or(pr.is_draft);

    let is_glass = crate::theme::current_material().is_glass();
    let mut menu = div()
        .id("merge-method-menu")
        .absolute()
        .top(px(46.0))
        .right(if is_glass { px(48.0) } else { px(60.0) })
        .w(px(292.0))
        .p_1p5()
        .rounded(px(16.0))
        .shadow(t.modal_shadow())
        .flex()
        .flex_col()
        .gap_0p5()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .child(squircle_surface(
            16.0,
            t.modal_surface,
            t.border_strong,
            Some(t.pane_top_highlight()),
        ));

    for m in methods {
        let is_selected = m.id == active.id;
        let mid = m.id;
        menu = menu.child(
            div()
                .id(SharedString::from(format!("merge-opt-{}", m.id)))
                .relative()
                .cursor_pointer()
                .px_2p5()
                .py_2()
                .rounded(px(10.0))
                .when(is_selected, |s| {
                    s.child(squircle_surface(
                        10.0,
                        t.surface_alt,
                        crate::theme::TRANSPARENT,
                        None,
                    ))
                })
                .hover(move |s| s.bg(t.surface_hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(v) = this.detail.as_mut() {
                        v.preferred_merge_method = Some(mid);
                        v.merge_menu_open = false;
                    }
                    if let Some(p) = this.current_pr() {
                        this.open_merge_modal_with_method(p, Some(mid), cx);
                    } else {
                        cx.notify();
                    }
                }))
                .flex()
                .items_start()
                .gap_2()
                .child(
                    div()
                        .w(px(14.0))
                        .pt(px(2.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(is_selected, |s| s.child(check_icon(12.0, t.accent))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(t.text_bright)
                                .child(m.label),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .line_height(px(15.0))
                                .text_color(t.muted)
                                .child(merge_method_description(m.id)),
                        ),
                ),
        );
    }

    let action_row =
        |id: &'static str,
         icon: AnyElement,
         title: &'static str,
         desc: &'static str,
         shortcut: &'static str,
         title_color: gpui::Rgba,
         on_click: Box<dyn Fn(&mut SupApp, &mut Context<SupApp>) + 'static>| {
            div()
                .id(id)
                .relative()
                .cursor_pointer()
                .px_2p5()
                .py_2()
                .rounded(px(10.0))
                .hover(move |s| s.bg(t.surface_hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(v) = this.detail.as_mut() {
                        v.merge_menu_open = false;
                    }
                    on_click(this, cx);
                }))
                .flex()
                .items_start()
                .gap_2()
                .child(
                    div()
                        .w(px(14.0))
                        .pt(px(2.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(title_color)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_family(crate::fonts::code_font_family())
                                        .text_color(t.faint)
                                        .child(shortcut),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .line_height(px(15.0))
                                .text_color(t.muted)
                                .child(desc),
                        ),
                )
        };

    let (draft_title, draft_desc, draft_action): (&'static str, &'static str, &'static str) =
        if is_draft {
            (
                "Mark ready for review",
                "Move draft PR out of draft status",
                "ready",
            )
        } else {
            (
                "Convert to draft",
                "Switch PR back to draft status",
                "draft",
            )
        };

    menu = menu
        .child(div().h(px(1.0)).mx_2().my_1().bg(t.border))
        .child(action_row(
            "merge-opt-comment",
            comment_icon(12.5, t.muted).into_any_element(),
            "Comment",
            "Leave a comment on this pull request",
            "M",
            t.text_bright,
            Box::new(|this, cx| {
                if let Some(p) = this.current_pr() {
                    this.open_comment_modal("comment", p, cx);
                } else {
                    cx.notify();
                }
            }),
        ))
        .child(action_row(
            "merge-opt-draft",
            draft_icon(12.5, t.muted).into_any_element(),
            draft_title,
            draft_desc,
            "W",
            t.text_bright,
            Box::new(move |this, cx| {
                if let Some(p) = this.current_pr() {
                    this.open_confirm_modal(draft_action, p, cx);
                } else {
                    cx.notify();
                }
            }),
        ))
        .child(action_row(
            "merge-opt-close",
            x_icon(11.5, t.red).into_any_element(),
            "Close pull request",
            "Close without merging",
            "X",
            t.red,
            Box::new(|this, cx| {
                if let Some(p) = this.current_pr() {
                    this.open_confirm_modal("close", p, cx);
                } else {
                    cx.notify();
                }
            }),
        ));

    let menu_el: AnyElement = if !crate::theme::is_screenshot_mode() {
        menu.with_spring(
            "merge-menu-spring",
            SpringAnimation::new(SpringConfig::new(460.0, 34.0, 1.0))
                .to(1.0_f32)
                .from(0.0_f32)
                .with_epsilon(0.005),
            |this, p| {
                let t = p.clamp(0.0, 1.0);
                this.top(px(38.0 + 8.0 * t)).opacity(t)
            },
        )
        .into_any_element()
    } else {
        menu.into_any_element()
    };

    div()
        .id("merge-menu-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                if let Some(v) = this.detail.as_mut() {
                    v.merge_menu_open = false;
                }
                cx.notify();
            }),
        )
        .child(menu_el)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_pr_header(
    pr: &PR,
    detail: Option<&PrDetail>,
    parsed_files: &[DiffFile],
    loading: bool,
    preferred_merge_method: Option<&'static str>,
    merge_menu_open: bool,
    merging: bool,
    cx: &mut Context<SupApp>,
) -> (AnyElement, AnyElement) {
    let title = detail
        .map(|d| d.title.as_str())
        .filter(|t| !t.is_empty())
        .unwrap_or(&pr.title)
        .to_string();
    let author = detail
        .and_then(|d| d.author.as_ref())
        .map(|a| a.login.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| pr.author_login())
        .to_string();
    let head = detail
        .map(|d| d.head_ref_name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&pr.head_ref_name)
        .to_string();
    let base = detail
        .map(|d| d.base_ref_name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("main")
        .to_string();
    let files_count = detail
        .map(|d| d.changed_files.max(d.files.nodes.len() as i64))
        .unwrap_or(parsed_files.len() as i64);
    let (adds, dels) = if !parsed_files.is_empty() && parsed_files.len() as i64 == files_count {
        let a: usize = parsed_files.iter().map(|f| f.additions).sum();
        let d: usize = parsed_files.iter().map(|f| f.deletions).sum();
        (a as i64, d as i64)
    } else {
        (
            detail.map(|d| d.additions).unwrap_or(pr.additions),
            detail.map(|d| d.deletions).unwrap_or(pr.deletions),
        )
    };

    let t = current_theme();
    let (changes_req, failed_checks) = detail
        .map(|d| {
            let (latest, _) = latest_review_states(d);
            let cr = d.review_decision.as_deref() == Some("CHANGES_REQUESTED")
                || latest.values().any(|s| s == "CHANGES_REQUESTED");
            let (_, fail, _) = count_checks(d.checks());
            (cr, fail)
        })
        .unwrap_or((false, 0));

    // Align PR detail status label & hue directly with the PR list view
    let list_status = status_kind(pr);
    let (state_label, state_fg) = match detail.map(|d| d.state.as_str()) {
        Some("MERGED") => ("Merged", t.purple),
        Some("CLOSED") => ("Closed", t.red_bright),
        _ if merging => (
            StatusKind::Merging.label(),
            t.status_color(StatusKind::Merging),
        ),
        _ => (list_status.label(), t.status_color(list_status)),
    };

    let is_blocked = changes_req || failed_checks > 0;

    let can_clean_merge = detail.is_some_and(|d| {
        d.state == "OPEN" && !d.is_draft && d.merge_state_status == "CLEAN" && !is_blocked
    });
    // While merging and once merged or closed, the button shows that instead of offering a merge.
    let settled = match detail.map(|d| d.state.as_str()) {
        Some("MERGED") => Some("Merged"),
        Some("CLOSED") => Some("Closed"),
        _ if merging => Some("Merging…"),
        _ => None,
    };

    let active_method = resolve_merge_method(detail, preferred_merge_method);
    let active_method_id = active_method.id;
    let primary_label = active_method.label;
    let green_pill = t.glass_green_pill();

    let (btn_bg, btn_hover, btn_border, btn_fg, btn_shadow): (
        gpui::Background,
        gpui::Background,
        gpui::Rgba,
        gpui::Rgba,
        Vec<gpui::BoxShadow>,
    ) = if can_clean_merge && settled.is_none() {
        (
            green_pill.fill,
            // Only half of the capsule is hovered, so tint it instead of covering its rim
            crate::theme::with_alpha(crate::theme::hex(0xffffff), 0.14).into(),
            green_pill.border,
            green_pill.fg,
            green_pill.shadow,
        )
    } else {
        (
            t.control_bg().into(),
            t.surface_hover.into(),
            t.border,
            t.text_bright,
            t.pill_shadow(),
        )
    };

    // Apple Liquid Glass split merge capsule: directional tinted gradient + continuous squircle rim + lift shadow
    let merge_btn_parts = div()
        .h_full()
        .flex()
        .items_center()
        // Hidden, not removed, so the header doesn't shift.
        .when(settled.is_some(), |s| s.invisible())
        .child(
            div()
                .id("pr-merge-btn")
                .cursor_pointer()
                .h_full()
                .pl_3p5()
                .pr_2()
                .rounded_l_full()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .line_height(px(14.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(btn_fg)
                .hover(move |s| s.bg(btn_hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = this.current_pr() {
                        this.open_merge_modal_with_method(p, Some(active_method_id), cx);
                    }
                }))
                .child(primary_label),
        )
        .child(
            div()
                .id("pr-merge-menu-btn")
                .cursor_pointer()
                .w(px(28.0))
                .h_full()
                .rounded_r_full()
                .flex()
                .items_center()
                .justify_center()
                .when(merge_menu_open, |s| s.bg(btn_hover))
                .hover(move |s| s.bg(btn_hover))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_merge_menu(cx)))
                .child(chevron_down_icon(11.0, btn_fg)),
        );
    let merge_btn = div()
        .relative()
        .h(px(30.0))
        .rounded(px(15.0))
        .shadow(btn_shadow)
        .flex()
        .items_center()
        .child(squircle_surface(15.0, btn_bg, btn_border, None))
        .child(merge_btn_parts)
        .when_some(settled, |s, label| {
            s.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .text_xs()
                    .line_height(px(14.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(state_fg)
                    .when(label == "Merging…", |s| {
                        s.child(spinner_icon("pr-merge-spin", 12.0, state_fg))
                    })
                    .child(label),
            )
        });

    let is_glass = crate::theme::current_material().is_glass();
    // Center: dark-debossed Sup logo locked dead-center in the window titlebar (matches list view)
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

    // Top utility bar shares the exact 50px invisible titlebar geometry as the PR list screen
    let top_row = div()
        .relative()
        .w_full()
        .h(px(50.0))
        .pl(px(94.0))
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
        .gap_3()
        .child(center_logo)
        .child(
            div()
                .relative()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .max_w(px(360.0))
                .child(
                    div()
                        .id("pr-back-btn")
                        .flex_none()
                        .cursor_pointer()
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(move |s| s.bg(t.surface_hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_detail(cx);
                        }))
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(arrow_left_icon(14.5, t.muted)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(13.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t.muted)
                                .child(pr.slug()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(14.5))
                                .font_family(crate::fonts::code_font_family())
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(t.text_bright)
                                .child(format!("#{}", pr.number)),
                        ),
                ),
        )
        .child(
            div()
                .relative()
                .flex()
                .items_center()
                .gap_2()
                .flex_none()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .when(loading, |s| {
                    s.child(
                        div()
                            .mr_0p5()
                            .child(spinner_icon("pr-hdr-spin", 13.5, t.amber)),
                    )
                })
                .child(merge_btn)
                .when(!OpenIn::installed().is_empty(), |s| {
                    s.child(
                        div()
                            .id("pr-open-in-btn")
                            .cursor_pointer()
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(t.surface_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(p) = this.current_pr() {
                                    this.open_pr_in(p, None, cx);
                                }
                            }))
                            .child(terminal_icon(17.0, t.muted)),
                    )
                })
                .child(
                    div()
                        .id("pr-open-browser-btn")
                        .cursor_pointer()
                        .w(px(32.0))
                        .h(px(32.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(move |s| s.bg(t.surface_hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(p) = this.current_pr() {
                                this.open_in_browser(&p);
                                this.action_status =
                                    Some(format!("Opened PR #{} in browser", p.number));
                                cx.notify();
                            }
                        }))
                        .child(github_icon(19.0, t.muted)),
                ),
        );

    // Concise meta row — aligns status with list view, eliminates duplicate commit/file counts
    let meta_row = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(state_fg)
                .child(state_label),
        )
        .child(div().text_xs().text_color(t.faint).child("·"))
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(current_theme().text)
                .child(author),
        )
        .child(div().text_xs().text_color(t.faint).child("·"))
        .child(branch_chip(&head))
        .child(div().text_xs().text_color(current_theme().faint).child("→"))
        .child(branch_chip(&base))
        .child(div().text_xs().text_color(current_theme().faint).child("·"))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .text_xs()
                .font_family(crate::fonts::code_font_family())
                .child(
                    div()
                        .text_color(current_theme().green_bright)
                        .child(format!("+{adds}")),
                )
                .child(
                    div()
                        .text_color(current_theme().red_bright)
                        .child(format!("−{dels}")),
                ),
        );

    let title_block = div()
        .w_full()
        .flex()
        .justify_center()
        .child(
            div()
                .w_full()
                .max_w(px(PR_CONTAINER_MAX_W))
                .px_6()
                .pt(px(14.0))
                .pb(px(10.0))
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_baseline()
                        .flex_wrap()
                        .gap_2()
                        .child({
                            let copy_title = title.clone();
                            div()
                                .id("pr-detail-title")
                                .cursor_pointer()
                                .rounded(px(6.0))
                                .text_size(px(18.0))
                                .line_height(px(23.0))
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(t.text_bright)
                                .hover(move |s| s.text_color(t.accent))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_pr_title(copy_title.clone(), cx);
                                }))
                                .child(title)
                        })
                        .child(
                            div()
                                .text_size(px(21.0))
                                .line_height(px(23.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .child(format!("#{}", pr.number)),
                        ),
                )
                .child(meta_row),
        )
        .into_any_element();

    (top_row.into_any_element(), title_block)
}

fn branch_chip(name: &str) -> impl IntoElement {
    let t = current_theme();
    div()
        .text_size(px(12.0))
        .font_family(crate::fonts::code_font_family())
        .text_color(t.text_secondary)
        .child(name.to_string())
}

fn render_tab_bar(
    _pr: &PR,
    detail: Option<&PrDetail>,
    active_tab: PrTab,
    search: Option<&DetailSearch>,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let tab_h = 34.0;
    let conv_count = detail.map(|d| d.comments.nodes.len() + d.review_threads.nodes.len());
    let files_count = detail.map(|d| d.changed_files.max(d.files.nodes.len() as i64) as usize);
    let commits_count = detail.map(|d| d.all_commits.nodes.len());
    let checks_summary = detail.map(count_pr_checks);
    let checks_count = checks_summary.map(|(p, f, pend)| p + f + pend);

    // Flush-left tabs aligned on the exact same 24pt rail as Back, title, meta, and cards
    let mut tabs = div().flex().flex_row().items_center().gap_5();
    for (idx, t) in PrTab::ALL.into_iter().enumerate() {
        let is_active = t == active_tab;
        let count = match t {
            PrTab::Conversation => conv_count,
            PrTab::Files => files_count,
            PrTab::Commits => commits_count,
            PrTab::Checks => checks_count,
        };
        let mut btn = div()
            .id(SharedString::from(format!("tab-{}", t.label())))
            .cursor_pointer()
            .relative()
            .h(px(tab_h))
            .flex()
            .items_center()
            .gap_1p5()
            .text_size(px(13.0))
            // Keep identical weight across active/inactive states so tabs never shift horizontally
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(if is_active {
                current_theme().text_bright
            } else {
                current_theme().muted
            })
            .hover(|s| s.text_color(current_theme().text_bright))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_detail_tab(t, cx);
            }))
            .child(t.label());

        if let Some(c) = count {
            // GitHub-style rounded counter pill on every tab; semantic tint on Checks (no X icon)
            let th = current_theme();
            let (pill_bg, pill_fg, pill_txt, bold) = if t == PrTab::Checks {
                match checks_summary {
                    Some((_, f, _)) if f > 0 => (th.del_bg, th.red_bright, f.to_string(), true),
                    Some((p, 0, 0)) if p > 0 => (th.add_bg, th.green_bright, p.to_string(), false),
                    _ => (
                        th.surface_alt,
                        if is_active {
                            th.text_secondary
                        } else {
                            th.muted
                        },
                        c.to_string(),
                        false,
                    ),
                }
            } else {
                (
                    th.surface_alt,
                    if is_active {
                        th.text_secondary
                    } else {
                        th.muted
                    },
                    c.to_string(),
                    false,
                )
            };
            btn = btn.child(
                div()
                    .h(px(18.0))
                    .min_w(px(18.0))
                    .px_1p5()
                    .rounded_full()
                    .bg(pill_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.0))
                    .line_height(px(12.0))
                    .font_weight(if bold {
                        gpui::FontWeight::SEMIBOLD
                    } else {
                        gpui::FontWeight::MEDIUM
                    })
                    .text_color(pill_fg)
                    .child(pill_txt),
            );
        } else {
            btn = btn.child(
                div()
                    .text_size(px(10.0))
                    .text_color(current_theme().faint)
                    .child(format!("{}", idx + 1)),
            );
        }

        if is_active {
            btn = btn.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(2.0))
                    .bg(current_theme().accent),
            );
        }

        tabs = tabs.child(btn);
    }

    let mut inner_bar = div()
        .w_full()
        .max_w(px(PR_CONTAINER_MAX_W))
        .h_full()
        .px_6()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(tabs);

    if let Some(s) = search {
        let th = current_theme();
        let search_body: AnyElement = if s.typing {
            text_field(
                InputId::TabSearch,
                &s.input,
                "Search tab…",
                FieldStyle::size(12.0),
                true,
                cx,
            )
        } else {
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_xs()
                .text_color(if s.input.is_empty() {
                    th.faint
                } else {
                    th.text_bright
                })
                .child(if s.input.is_empty() {
                    "Search tab…".to_string()
                } else {
                    s.input.text.clone()
                })
                .into_any_element()
        };
        inner_bar = inner_bar.child(
            div()
                .relative()
                .min_w(px(160.0))
                .max_w(px(260.0))
                .h(px(24.0))
                .px_3()
                .rounded(px(12.0))
                .cursor(gpui::CursorStyle::IBeam)
                .when(s.typing, |d| d.shadow(th.pill_shadow()))
                .flex()
                .items_center()
                .gap_1p5()
                .child(squircle_surface(
                    12.0,
                    if s.typing {
                        th.control_bg()
                    } else {
                        th.chrome_surface()
                    },
                    th.border,
                    None,
                ))
                .child(div().flex_none().text_xs().text_color(th.muted).child("/"))
                .child(search_body),
        );
    }

    div()
        .w_full()
        .h(px(tab_h))
        .border_b_1()
        .border_color(current_theme().border)
        .flex()
        .justify_center()
        .child(inner_bar)
        .into_any_element()
}

fn lazy_card(
    walk: &mut super::lazy::Walk,
    child: usize,
    build: impl FnOnce() -> AnyElement,
) -> AnyElement {
    match walk.card(child) {
        None => build(),
        Some(height) => div().w_full().flex_none().h(px(height)).into_any_element(),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_conversation_tab(
    app: &SupApp,
    pr: &PR,
    detail: Option<&PrDetail>,
    loading: bool,
    err: Option<&str>,
    show_sidebar: bool,
    is_preview: bool,
    viewport: gpui::Size<gpui::Pixels>,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    if let Some(e) = err
        && detail.is_none()
    {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(current_theme().red_bright)
            .child(format!("Failed to load pull request: {e}"))
            .into_any_element();
    }

    let Some(d) = detail else {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(current_theme().amber)
            // Blank while loading: text here only flickers in and out.
            .when(!loading, |el| el.child("No details loaded"))
            .into_any_element();
    };

    let search_q = app
        .detail
        .as_ref()
        .and_then(|v| v.search.as_ref())
        .map(|s| s.input.as_str().to_lowercase())
        .filter(|q| !q.is_empty());

    let mut timeline = div().flex().flex_col().gap_0().w_full().min_w_0();
    let mut children = 0;

    if !show_sidebar {
        timeline = timeline
            .child(render_compact_sidebar(pr, d))
            .child(div().h(px(14.0)));
        children += 2;
    }

    let (scroll_handle, heights) = match app.detail.as_ref() {
        Some(v) if !is_preview => (v.conv_scroll.clone(), v.conv_heights.clone()),
        _ => (app.preview_scroll.clone(), app.preview_heights.clone()),
    };
    // Anything that changes what a card says.
    let content = {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        // The address alone can repeat: a later refresh may be allocated where this one was.
        (std::ptr::from_ref(d) as usize).hash(&mut h);
        super::lazy::hash_shape(d, &mut h);
        d.url.hash(&mut h);
        app.image_generation.hash(&mut h);
        crate::fonts::ui_font_family().hash(&mut h);
        crate::fonts::code_font_family().hash(&mut h);
        h.finish()
    };
    // What only changes how it wraps.
    let layout = {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        app.preview_w.map(f32::to_bits).hash(&mut h);
        viewport.width.as_f32().to_bits().hash(&mut h);
        h.finish()
    };
    let mut walk = super::lazy::Walk::new(
        heights,
        content,
        layout,
        -scroll_handle.offset().y.as_f32(),
        viewport.height.as_f32(),
    );

    // 1. Opening description card
    let author_login = login(&d.author);
    timeline = timeline.child(lazy_card(&mut walk, children, || {
        render_comment_card(
            app,
            author_login,
            d.created_at,
            &d.body,
            true,
            true,
            search_q.as_deref(),
            cx,
        )
    }));
    children += 1;

    // 2. Build chronological timeline items
    enum Item<'a> {
        Comment {
            at: Option<DateTime<Utc>>,
            author: &'a str,
            body: &'a str,
        },
        Review {
            at: Option<DateTime<Utc>>,
            author: &'a str,
            state: &'a str,
            body: &'a str,
        },
        Thread {
            at: Option<DateTime<Utc>>,
            thread: &'a ReviewThread,
        },
        Commit {
            at: Option<DateTime<Utc>>,
            commit: &'a PrCommit,
        },
    }

    impl<'a> Item<'a> {
        fn at(&self) -> Option<DateTime<Utc>> {
            match self {
                Item::Comment { at, .. }
                | Item::Review { at, .. }
                | Item::Thread { at, .. }
                | Item::Commit { at, .. } => *at,
            }
        }
    }

    let mut items: Vec<Item<'_>> = Vec::new();
    for c in &d.comments.nodes {
        items.push(Item::Comment {
            at: c.created_at,
            author: login(&c.author),
            body: &c.body,
        });
    }
    for r in &d.reviews.nodes {
        if r.state == "PENDING"
            || (r.state == "COMMENTED" && parse_markdown_cached(&r.body).blocks.is_empty())
        {
            continue;
        }
        items.push(Item::Review {
            at: r.submitted_at,
            author: login(&r.author),
            state: &r.state,
            body: &r.body,
        });
    }
    for t in &d.review_threads.nodes {
        if let Some(first) = t.comments.nodes.first() {
            items.push(Item::Thread {
                at: first.created_at,
                thread: t,
            });
        }
    }
    for c in &d.all_commits.nodes {
        items.push(Item::Commit {
            at: c.commit.committed_date,
            commit: c,
        });
    }
    items.sort_by_key(|it| it.at());

    let connector = || {
        div()
            .pl(px(16.0))
            .h(px(12.0))
            .child(div().w(px(1.0)).h_full().bg(current_theme().border))
    };

    let mut i = 0;
    while i < items.len() {
        timeline = timeline.child(connector());
        walk.gap(12.0);
        children += 1;
        match &items[i] {
            Item::Comment { at, author, body } => {
                timeline = timeline.child(lazy_card(&mut walk, children, || {
                    render_comment_card(
                        app,
                        author,
                        *at,
                        body,
                        *author == author_login,
                        false,
                        search_q.as_deref(),
                        cx,
                    )
                }));
                i += 1;
            }
            Item::Review {
                at,
                author,
                state,
                body,
            } => {
                timeline = timeline.child(lazy_card(&mut walk, children, || {
                    render_review_item(app, author, *at, state, body, search_q.as_deref(), cx)
                }));
                i += 1;
            }
            Item::Thread { thread, .. } => {
                timeline = timeline.child(lazy_card(&mut walk, children, || {
                    render_thread_item(app, thread, search_q.as_deref(), cx)
                }));
                i += 1;
            }
            Item::Commit { .. } => {
                let mut group = Vec::new();
                while i < items.len() {
                    if let Item::Commit { commit, .. } = &items[i] {
                        group.push(*commit);
                        i += 1;
                    } else {
                        break;
                    }
                }
                timeline = timeline.child(lazy_card(&mut walk, children, || {
                    render_commit_group(&group).into_any_element()
                }));
            }
        }
        children += 1;
    }

    // 3. Merge readiness box
    let awaiting = render_awaiting_approval_row(app, pr, d, !is_preview, cx);
    timeline = timeline
        .child(connector())
        .child(render_merge_box(d, awaiting))
        .child(div().h(px(32.0)));
    let timeline = timeline.on_children_prepainted(walk.finish());

    if is_preview {
        return div()
            .id("preview-conv-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&scroll_handle)
            .px_6()
            .pt_5()
            .pb_8()
            .child(div().w_full().child(timeline))
            .into_any_element();
    }

    // GitHub wide-screen layout: full-width scroll canvas (so wheel scrolling works in outer margins)
    // wrapping a centered 1280px container where the conversation column and 280px right sidebar
    // sit side-by-side without ever pushing the sidebar off the right edge.
    let mut container = div()
        .w_full()
        .min_w_0()
        .max_w(px(PR_CONTAINER_MAX_W))
        .px_6()
        .pt_5()
        .pb_8()
        .flex()
        .flex_row()
        .gap(px(32.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .self_start()
                .overflow_x_hidden()
                .child(timeline),
        );

    if show_sidebar {
        container = container.child(sticky(render_right_sidebar(pr, d, cx), SIDEBAR_W));
    }

    div()
        .id("pr-conv-scroll")
        .flex_1()
        .min_w_0()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .track_scroll(&scroll_handle)
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .justify_center()
                .child(container),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_comment_card(
    app: &SupApp,
    author: &str,
    at: Option<DateTime<Utc>>,
    body: &str,
    is_author: bool,
    is_description: bool,
    search_q: Option<&str>,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let th = current_theme();
    let highlighted = search_q
        .is_some_and(|q| body.to_lowercase().contains(q) || author.to_lowercase().contains(q));

    let parsed = parse_markdown_cached(body);
    let blocks = &parsed.blocks;

    let body_el = if blocks.is_empty() && is_description {
        div()
            .text_sm()
            .italic()
            .text_color(th.faint)
            .child("No description provided.")
            .into_any_element()
    } else {
        div()
            .w_full()
            .min_w_0()
            .child(render_markdown_blocks(app, blocks, cx))
            .into_any_element()
    };

    // Opening PR description sits directly on the background (no redundant outer card);
    // conversation replies keep subtle surface cards below.
    let mut card = if is_description {
        div()
            .w_full()
            .min_w_0()
            .pb_5()
            .border_b_1()
            .border_color(if highlighted { th.accent } else { th.divider })
            .flex()
            .flex_col()
            .gap_3()
    } else {
        div()
            .relative()
            .w_full()
            .min_w_0()
            .px_4()
            .py(px(12.0))
            .rounded(px(12.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(squircle_surface(
                12.0,
                th.surface,
                if highlighted { th.accent } else { th.divider },
                None,
            ))
    };

    card = card
        .child(
            div()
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
                                .text_size(px(13.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(th.text_bright)
                                .child(author.to_string()),
                        )
                        .child(div().text_xs().text_color(th.faint).child("·"))
                        .child(
                            div()
                                .text_xs()
                                .text_color(th.muted)
                                .child(if is_description {
                                    format!("opened {}", rel_time(at))
                                } else {
                                    format!("commented {}", rel_time(at))
                                }),
                        ),
                )
                .when(is_author, |s| {
                    s.child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(th.faint)
                            .child("Author"),
                    )
                }),
        )
        .child(body_el);

    card.into_any_element()
}

fn render_review_item(
    app: &SupApp,
    author: &str,
    at: Option<DateTime<Utc>>,
    state: &str,
    body: &str,
    search_q: Option<&str>,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let (verb, accent) = match state {
        "APPROVED" => ("approved these changes", current_theme().green_bright),
        "CHANGES_REQUESTED" => ("requested changes", current_theme().red_bright),
        "DISMISSED" => ("had a review dismissed", current_theme().muted),
        _ => ("reviewed", current_theme().cyan),
    };

    let parsed = parse_markdown_cached(body);
    if parsed.blocks.is_empty() {
        return div()
            .px_4()
            .py_1p5()
            .flex()
            .items_center()
            .gap_2p5()
            .child(div().w(px(8.0)).h(px(8.0)).bg(accent))
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(current_theme().text_bright)
                    .child(author.to_string()),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(current_theme().muted)
                    .child(format!("{verb} · {}", rel_time(at))),
            )
            .into_any_element();
    }

    let highlighted = search_q.is_some_and(|q| body.to_lowercase().contains(q));
    let blocks = &parsed.blocks;
    div()
        .w_full()
        .relative()
        .bg(current_theme().surface)
        .border_1()
        .border_color(if highlighted {
            current_theme().accent
        } else {
            current_theme().border
        })
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(3.0))
                .bg(accent),
        )
        .child(
            div()
                .pl_5()
                .pr_4()
                .py_2p5()
                .bg(current_theme().surface_alt)
                .border_b_1()
                .border_color(current_theme().border)
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(7.0)).h(px(7.0)).bg(accent))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(current_theme().text_bright)
                        .child(author.to_string()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(current_theme().muted)
                        .child(format!("{verb} {}", rel_time(at))),
                ),
        )
        .child(
            div()
                .pl_5()
                .pr_4()
                .py_3()
                .child(render_markdown_blocks(app, blocks, cx)),
        )
        .into_any_element()
}

fn thread_loc(t: &ReviewThread) -> String {
    if let Some(l) = t.line {
        format!("{}:{l}", t.path)
    } else if let Some(l) = t.original_line {
        format!("{}:{l}", t.path)
    } else {
        t.path.clone()
    }
}

fn render_thread_item(
    app: &SupApp,
    t: &ReviewThread,
    search_q: Option<&str>,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let loc = thread_loc(t);
    if t.is_resolved {
        let n = t.comments.nodes.len();
        return div()
            .px_4()
            .py_2()
            .bg(current_theme().surface)
            .border_1()
            .border_color(current_theme().divider)
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(7.0)).h(px(7.0)).bg(current_theme().green))
                    .child(
                        div()
                            .text_xs()
                            .text_color(current_theme().muted)
                            .child("Resolved conversation on"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family(crate::fonts::code_font_family())
                            .text_color(current_theme().cyan)
                            .child(loc),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(current_theme().faint)
                    .child(format!(
                        "{n} {}",
                        if n == 1 { "comment" } else { "comments" }
                    )),
            )
            .into_any_element();
    }

    let highlighted = search_q.is_some_and(|q| {
        loc.to_lowercase().contains(q)
            || t.comments
                .nodes
                .iter()
                .any(|c| c.body.to_lowercase().contains(q))
    });

    let mut card = div()
        .w_full()
        .relative()
        .rounded(px(12.0))
        .overflow_hidden()
        .child(squircle_surface(
            12.0,
            current_theme().surface,
            if highlighted {
                current_theme().accent
            } else {
                current_theme().divider
            },
            None,
        ))
        .child(
            div()
                .px_4()
                .py_2()
                .bg(current_theme().chrome_surface())
                .border_b_1()
                .border_color(current_theme().divider)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_family(crate::fonts::code_font_family())
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(current_theme().text_secondary)
                        .child(loc),
                )
                .when(t.is_outdated, |s| {
                    s.child(
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded_xs()
                            .bg(current_theme().chip_bg)
                            .text_size(px(10.5))
                            .text_color(current_theme().muted)
                            .child("Outdated"),
                    )
                }),
        );

    // Compact diff hunk excerpt (last 3 lines: context + deletion + addition, matching Files changed)
    if let Some(first) = t.comments.nodes.first()
        && !first.diff_hunk.is_empty()
    {
        let hunk_lines: Vec<&str> = first
            .diff_hunk
            .lines()
            .filter(|l| !l.starts_with("@@"))
            .collect();
        let tail = if hunk_lines.len() > 3 {
            &hunk_lines[hunk_lines.len() - 3..]
        } else {
            &hunk_lines[..]
        };
        let mut snippet = div()
            .w_full()
            .bg(current_theme().bg)
            .border_b_1()
            .border_color(current_theme().divider)
            .py_1();
        for l in tail {
            let (bg, fg) = if l.starts_with('+') {
                (current_theme().add_bg, current_theme().add_num)
            } else if l.starts_with('-') {
                (current_theme().del_bg, current_theme().del_num)
            } else {
                (current_theme().bg, current_theme().text_secondary)
            };
            snippet = snippet.child(
                div()
                    .w_full()
                    .px_4()
                    .py_0p5()
                    .bg(bg)
                    .text_size(px(11.5))
                    .font_family(crate::fonts::code_font_family())
                    .text_color(fg)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(l.replace('\t', "    ")),
            );
        }
        card = card.child(snippet);
    }

    for (idx, c) in t.comments.nodes.iter().enumerate() {
        let parsed = parse_markdown_cached(&c.body);
        let blocks = &parsed.blocks;
        card = card.child(
            div()
                .px_4()
                .py_2p5()
                .when(idx > 0, |s| {
                    s.border_t_1().border_color(current_theme().divider)
                })
                .flex()
                .flex_col()
                .gap_1p5()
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
                                .child(login(&c.author).to_string()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(current_theme().muted)
                                .child(rel_time(c.created_at)),
                        ),
                )
                .child(render_markdown_blocks(app, blocks, cx)),
        );
    }

    card.into_any_element()
}

fn render_commit_group(commits: &[&PrCommit]) -> AnyElement {
    let Some(first) = commits.first() else {
        return div().into_any_element();
    };
    let author = first.author_name().to_string();
    let n = commits.len();
    let mut box_el = div()
        .relative()
        .pl(px(12.5))
        .pr_4()
        .py_1()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .absolute()
                .left(px(16.0))
                .top_0()
                .bottom_0()
                .w(px(1.0))
                .bg(current_theme().border),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2p5()
                .child(
                    div()
                        .w(px(8.0))
                        .h(px(8.0))
                        .rounded_full()
                        .bg(current_theme().bg)
                        .border_1()
                        .border_color(current_theme().muted),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(current_theme().text)
                        .child(author),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(current_theme().muted)
                        .child(format!(
                            "added {} {} · {}",
                            n,
                            if n == 1 { "commit" } else { "commits" },
                            rel_time(first.commit.committed_date)
                        )),
                ),
        );

    for (i, c) in commits.iter().enumerate() {
        if i == 5 {
            box_el = box_el.child(
                div()
                    .pl_4()
                    .text_xs()
                    .text_color(current_theme().faint)
                    .child(format!("… {} more in Commits", n - 5)),
            );
            break;
        }
        box_el = box_el.child(
            div()
                .pl(px(18.0))
                .flex()
                .items_center()
                .gap_2p5()
                .child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .bg(current_theme().chip_bg)
                        .text_size(px(11.0))
                        .font_family(crate::fonts::code_font_family())
                        .text_color(current_theme().muted)
                        .child(c.commit.abbreviated_oid.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_xs()
                        .text_color(current_theme().text_secondary)
                        .child(c.commit.message_headline.clone()),
                ),
        );
    }

    box_el.into_any_element()
}

/// GitHub's "workflows awaiting approval" row; `actionable` adds its approve button.
fn render_awaiting_approval_row(
    app: &SupApp,
    pr: &PR,
    d: &PrDetail,
    actionable: bool,
    cx: &mut Context<SupApp>,
) -> Option<AnyElement> {
    let waiting = d.runs_awaiting_approval().len();
    if waiting == 0 {
        return None;
    }
    let t = current_theme();
    let busy = app.approving_workflows.contains(&pr.key());
    let button = div()
        .id("pr-approve-workflows-btn")
        .relative()
        .flex_none()
        .h(px(28.0))
        .px_3()
        .rounded(px(6.0))
        .border_1()
        .border_color(t.border_strong)
        .bg(t.control_bg())
        .flex()
        .items_center()
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(t.text_bright)
        .when(!busy, |s| {
            s.cursor_pointer()
                .hover(move |s| s.bg(t.surface_hover))
                .on_click(cx.listener(|this, _, _, cx| this.approve_workflows(cx)))
        })
        // The hidden label keeps the button's width while the spinner shows.
        .child(
            div()
                .when(busy, |s| s.opacity(0.0))
                .child("Approve workflows to run"),
        )
        .when(busy, |s| {
            s.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(spinner_icon("pr-approve-workflows-spin", 13.0, t.muted)),
            )
        });
    Some(
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.text_bright)
                            .child(format!("{} awaiting approval", plural(waiting, "workflow"))),
                    )
                    .child(div().text_xs().text_color(t.muted).child(if waiting == 1 {
                        "This workflow requires approval from a maintainer."
                    } else {
                        "These workflows require approval from a maintainer."
                    })),
            )
            .when(actionable, |s| s.child(button))
            .into_any_element(),
    )
}

fn render_merge_box(d: &PrDetail, awaiting: Option<AnyElement>) -> AnyElement {
    struct StatusRow {
        ok: i8, // 1 good, 0 caution, -1 bad
        title: String,
        sub: String,
        merged: bool,
    }
    let mut rows = Vec::new();
    match d.state.as_str() {
        "MERGED" => rows.push(StatusRow {
            ok: 1,
            title: "Pull request successfully merged and closed".into(),
            sub: String::new(),
            merged: true,
        }),
        "CLOSED" => rows.push(StatusRow {
            ok: -1,
            title: "Closed with unmerged commits".into(),
            sub: String::new(),
            merged: false,
        }),
        _ => {
            if d.is_draft {
                rows.push(StatusRow {
                    ok: 0,
                    title: "This pull request is still a draft".into(),
                    sub: "Mark it ready to notify reviewers and allow merging".into(),
                    merged: false,
                });
            }
            let (latest, order) = latest_review_states(d);
            let mut approvers = Vec::new();
            let mut blockers = Vec::new();
            for l in &order {
                match latest.get(l).map(String::as_str) {
                    Some("APPROVED") => approvers.push(l.as_str()),
                    Some("CHANGES_REQUESTED") => blockers.push(l.as_str()),
                    _ => {}
                }
            }
            let dec = d.review_decision.as_deref().unwrap_or("");
            if dec == "CHANGES_REQUESTED" || !blockers.is_empty() {
                rows.push(StatusRow {
                    ok: -1,
                    title: "Changes requested".into(),
                    sub: format!(
                        "{} requesting changes by {}",
                        plural(blockers.len(), "review"),
                        blockers.join(", ")
                    ),
                    merged: false,
                });
            } else if dec == "APPROVED" || (dec.is_empty() && !approvers.is_empty()) {
                rows.push(StatusRow {
                    ok: 1,
                    title: "Changes approved".into(),
                    sub: format!(
                        "{} by {}",
                        plural(approvers.len(), "approving review"),
                        approvers.join(", ")
                    ),
                    merged: false,
                });
            } else if dec == "REVIEW_REQUIRED" {
                rows.push(StatusRow {
                    ok: 0,
                    title: "Review required".into(),
                    sub: "At least 1 approving review is required to merge".into(),
                    merged: false,
                });
            } else {
                rows.push(StatusRow {
                    ok: 0,
                    title: "No reviews yet".into(),
                    sub: String::new(),
                    merged: false,
                });
            }

            let checks = d.checks();
            if !checks.is_empty() {
                let (passed, failed, pending) = count_pr_checks(d);
                if failed > 0 {
                    rows.push(StatusRow {
                        ok: -1,
                        title: "Some checks were not successful".into(),
                        sub: format!("{failed} failing, {passed} successful, {pending} pending"),
                        merged: false,
                    });
                } else if pending > 0 {
                    rows.push(StatusRow {
                        ok: 0,
                        title: "Some checks haven't completed yet".into(),
                        sub: format!("{pending} pending, {passed} successful"),
                        merged: false,
                    });
                } else {
                    rows.push(StatusRow {
                        ok: 1,
                        title: "All checks have passed".into(),
                        sub: plural(passed, "successful check"),
                        merged: false,
                    });
                }
            }

            match d.mergeable.as_str() {
                "MERGEABLE" => rows.push(StatusRow {
                    ok: 1,
                    title: "This branch has no conflicts with the base branch".into(),
                    sub: String::new(),
                    merged: false,
                }),
                "CONFLICTING" => rows.push(StatusRow {
                    ok: -1,
                    title: "This branch has conflicts that must be resolved".into(),
                    sub: String::new(),
                    merged: false,
                }),
                _ => rows.push(StatusRow {
                    ok: 0,
                    title: "Checking for ability to merge…".into(),
                    sub: String::new(),
                    merged: false,
                }),
            }
        }
    }

    let overall_color = if rows.iter().any(|r| r.ok < 0) {
        current_theme().red
    } else if rows.iter().any(|r| r.ok == 0) {
        current_theme().amber
    } else if rows.iter().any(|r| r.merged) {
        current_theme().purple
    } else {
        current_theme().green
    };

    let mut card = div()
        .w_full()
        .relative()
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
                .bg(overall_color),
        );

    let has_awaiting = awaiting.is_some();
    if let Some(row) = awaiting {
        card = card.child(
            div()
                .pl_5()
                .pr_4()
                .py_3()
                .flex()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .mt(px(5.0))
                        .w(px(8.0))
                        .h(px(8.0))
                        .flex_none()
                        .bg(current_theme().amber),
                )
                .child(row),
        );
    }
    for (i, r) in rows.into_iter().enumerate() {
        let dot = if r.merged {
            current_theme().purple
        } else if r.ok > 0 {
            current_theme().green_bright
        } else if r.ok < 0 {
            current_theme().red_bright
        } else {
            current_theme().amber
        };
        card = card.child(
            div()
                .pl_5()
                .pr_4()
                .py_3()
                .when(i > 0 || has_awaiting, |s| {
                    s.border_t_1().border_color(current_theme().divider)
                })
                .flex()
                .items_start()
                .gap_3()
                .child(div().mt(px(5.0)).w(px(8.0)).h(px(8.0)).flex_none().bg(dot))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(current_theme().text_bright)
                                .child(r.title),
                        )
                        .when(!r.sub.is_empty(), |s| {
                            s.child(
                                div()
                                    .text_xs()
                                    .text_color(current_theme().muted)
                                    .child(r.sub),
                            )
                        }),
                ),
        );
    }

    card.into_any_element()
}

fn render_right_sidebar(pr: &PR, d: &PrDetail, cx: &mut Context<SupApp>) -> AnyElement {
    let (latest, order) = latest_review_states(d);
    let requested = requested_reviewers(pr, d);

    let mut rev_sec = div().flex().flex_col().gap_2().child(
        div()
            .text_size(px(11.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(current_theme().muted)
            .child("REVIEWERS"),
    );

    let mut any_rev = false;
    for login_name in &order {
        let state = latest.get(login_name).map(String::as_str).unwrap_or("");
        let (state_fg, label, bold) = match state {
            "APPROVED" => (current_theme().green_bright, "Approved", true),
            "CHANGES_REQUESTED" => (current_theme().red_bright, "Denied", true),
            _ => (current_theme().muted, "Commented", false),
        };
        rev_sec = rev_sec.child(
            div()
                .h(px(24.0))
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(current_theme().text_bright)
                        .child(login_name.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(if bold {
                            gpui::FontWeight::SEMIBOLD
                        } else {
                            gpui::FontWeight::NORMAL
                        })
                        .text_color(state_fg)
                        .child(label),
                ),
        );
        any_rev = true;
    }
    for name in &requested {
        if latest.contains_key(name) {
            continue;
        }
        rev_sec = rev_sec.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(current_theme().text)
                        .child(name.clone()),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(current_theme().amber)
                        .child("Pending"),
                ),
        );
        any_rev = true;
    }
    if !any_rev {
        rev_sec = rev_sec.child(
            div()
                .text_xs()
                .text_color(current_theme().faint)
                .child("No reviewers"),
        );
    }

    let mut assign_sec = div().flex().flex_col().gap_1p5().child(
        div()
            .text_size(px(11.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(current_theme().muted)
            .child("ASSIGNEES"),
    );
    if d.assignees.nodes.is_empty() {
        assign_sec = assign_sec.child(
            div()
                .text_xs()
                .text_color(current_theme().faint)
                .child("No one assigned"),
        );
    } else {
        for a in &d.assignees.nodes {
            assign_sec = assign_sec.child(
                div()
                    .text_size(px(12.5))
                    .text_color(current_theme().text)
                    .child(a.login.clone()),
            );
        }
    }

    let hover = current_theme().text_bright;
    let mut label_sec = div().flex().flex_col().gap_2().child(
        div()
            .id("edit-labels")
            .cursor_pointer()
            .flex()
            .justify_between()
            .text_size(px(11.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(current_theme().muted)
            .hover(move |s| s.text_color(hover))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(pr) = this.current_pr() {
                    this.open_label_picker(pr, cx);
                }
            }))
            .child("LABELS")
            .child("Edit"),
    );
    if d.labels.nodes.is_empty() {
        label_sec = label_sec.child(
            div()
                .text_xs()
                .text_color(current_theme().faint)
                .child("None yet"),
        );
    } else {
        let mut wrap = div().flex().flex_row().flex_wrap().gap_1p5();
        for l in &d.labels.nodes {
            let (bg, fg) = label_colors(&l.color);
            wrap = wrap.child(
                div()
                    .px_2()
                    .py_0p5()
                    .bg(bg)
                    .text_size(px(11.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(l.name.clone()),
            );
        }
        label_sec = label_sec.child(wrap);
    }

    // Right sidebar sits directly beside the conversation column inside the 1280px GitHub rail
    div()
        .w(px(SIDEBAR_W))
        .flex_none()
        .pt_0p5()
        .flex()
        .flex_col()
        .gap_3()
        .child(rev_sec)
        .child(div().h(px(1.0)).w_full().bg(current_theme().divider))
        .child(assign_sec)
        .child(div().h(px(1.0)).w_full().bg(current_theme().divider))
        .child(label_sec)
        .into_any_element()
}

fn render_compact_sidebar(pr: &PR, d: &PrDetail) -> AnyElement {
    let t = current_theme();
    let (latest, order) = latest_review_states(d);
    let mut row = div().flex().flex_row().flex_wrap().items_center().gap_3();

    // Render reviewers as clean plain text ("Reviewer · mike") so they never read as GitHub labels
    let mut reviewers: Vec<(String, gpui::Rgba)> = Vec::new();
    for login_name in &order {
        let state_col = match latest.get(login_name).map(String::as_str) {
            Some("APPROVED") => t.green_bright,
            Some("CHANGES_REQUESTED") => t.red_bright,
            _ => t.text_secondary,
        };
        reviewers.push((login_name.clone(), state_col));
    }
    for name in requested_reviewers(pr, d) {
        if !latest.contains_key(&name) {
            reviewers.push((name, t.amber));
        }
    }
    if !reviewers.is_empty() {
        let mut rev_group = div().flex().items_center().gap_1p5().text_xs();
        rev_group = rev_group
            .child(div().text_color(t.faint).child("Reviewer"))
            .child(div().text_color(t.faint).child("·"));
        for (i, (name, col)) in reviewers.into_iter().enumerate() {
            if i > 0 {
                rev_group = rev_group.child(div().text_color(t.faint).child(","));
            }
            rev_group = rev_group.child(
                div()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(col)
                    .child(name),
            );
        }
        row = row.child(rev_group);
    }

    for l in &d.labels.nodes {
        let (bg, fg) = label_colors(&l.color);
        row = row.child(
            div()
                .px_2p5()
                .py_0p5()
                .rounded_full()
                .bg(bg)
                .text_size(px(11.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(fg)
                .child(l.name.clone()),
        );
    }
    row.into_any_element()
}

pub(crate) fn render_markdown_blocks(
    app: &SupApp,
    blocks: &[MdBlock],
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let mut col = div().flex().flex_col().gap_2p5().w_full().min_w_0();

    for (bi, block) in blocks.iter().enumerate() {
        match block {
            MdBlock::Heading { level, text } => {
                let (sz, lh, pt) = match level {
                    1 => (17.0, 23.0, 4.0),
                    2 => (15.0, 21.0, 4.0),
                    3 => (13.5, 19.5, 2.0),
                    _ => (13.0, 19.0, 2.0),
                };
                col = col.child(div().pt(px(pt)).child(render_inline_text_styled(
                    app,
                    text,
                    px(sz),
                    px(lh),
                    current_theme().text_bright,
                    true,
                )));
            }
            MdBlock::Paragraph(text) => {
                col = col.child(render_inline_text(app, text));
            }
            MdBlock::Bullet { text, checked } => {
                let marker = match checked {
                    Some(true) => div()
                        .mt(px(3.0))
                        .w(px(14.0))
                        .h(px(14.0))
                        .bg(current_theme().add_bg)
                        .border_1()
                        .border_color(current_theme().green)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.0))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(current_theme().green_bright)
                        .child("✓")
                        .into_any_element(),
                    Some(false) => div()
                        .mt(px(3.0))
                        .w(px(14.0))
                        .h(px(14.0))
                        .bg(current_theme().bg)
                        .border_1()
                        .border_color(current_theme().border_strong)
                        .into_any_element(),
                    None => div()
                        .mt(px(7.0))
                        .w(px(5.0))
                        .h(px(5.0))
                        .bg(current_theme().muted)
                        .into_any_element(),
                };
                col = col.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap_2p5()
                        .pl_1()
                        .child(marker)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(render_inline_text(app, text)),
                        ),
                );
            }
            MdBlock::Numbered { marker, text } => {
                col = col.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap_2()
                        .pl_1()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .line_height(px(21.5))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(current_theme().muted)
                                .child(marker.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(render_inline_text(app, text)),
                        ),
                );
            }
            MdBlock::Quote(text) => {
                col = col.child(
                    div()
                        .pl_3()
                        .py_1()
                        .border_l_2()
                        .border_color(current_theme().border_strong)
                        .text_size(px(13.0))
                        .text_color(current_theme().muted)
                        .child(text.clone()),
                );
            }
            MdBlock::CodeBlock { lang, code } => {
                col = col.child(
                    div()
                        .w_full()
                        .bg(current_theme().bg)
                        .border_1()
                        .border_color(current_theme().border)
                        .overflow_hidden()
                        .when(!lang.is_empty(), |s| {
                            s.child(
                                div()
                                    .px_3()
                                    .py_1()
                                    .bg(current_theme().surface_alt)
                                    .border_b_1()
                                    .border_color(current_theme().divider)
                                    .text_size(px(10.5))
                                    .font_family(crate::fonts::code_font_family())
                                    .text_color(current_theme().muted)
                                    .child(lang.clone()),
                            )
                        })
                        .child(
                            div()
                                .px_3()
                                .py_2p5()
                                .text_size(px(12.0))
                                .line_height(px(18.0))
                                .font_family(crate::fonts::code_font_family())
                                .text_color(current_theme().text)
                                .child(code.clone()),
                        ),
                );
            }
            MdBlock::Table(table) => {
                col = col.child(render_markdown_table(app, bi, table, cx));
            }
            MdBlock::Image { url, alt, width } => {
                col = col.child(render_inline_image(app, bi, url, alt, *width, cx));
            }
            MdBlock::Rule => {
                col = col.child(div().my_1().h(px(1.0)).w_full().bg(current_theme().border));
            }
        }
    }

    col.into_any_element()
}

fn render_inline_text(app: &SupApp, text: &str) -> AnyElement {
    let th = current_theme();
    render_inline_text_styled(app, text, px(14.0), px(21.5), th.text, false)
}

fn push_styled_span(
    span: &InlineSpan,
    full: &mut String,
    highlights: &mut Vec<(std::ops::Range<usize>, HighlightStyle)>,
    th: crate::theme::Theme,
) {
    match span {
        InlineSpan::Text(s) => full.push_str(s),
        InlineSpan::Code(c) => {
            let start = full.len();
            full.push('\u{200A}');
            full.push_str(c);
            full.push('\u{200A}');
            let end = full.len();
            highlights.push((
                start..end,
                HighlightStyle {
                    color: Some(th.text_bright.into()),
                    background_color: Some(th.chip_bg.into()),
                    font_weight: Some(FontWeight::MEDIUM),
                    ..Default::default()
                },
            ));
        }
        InlineSpan::Bold(b) => {
            let start = full.len();
            full.push_str(b);
            let end = full.len();
            highlights.push((
                start..end,
                HighlightStyle {
                    color: Some(th.text_bright.into()),
                    font_weight: Some(FontWeight::BOLD),
                    ..Default::default()
                },
            ));
        }
        InlineSpan::BoldCode(c) => {
            let start = full.len();
            full.push('\u{200A}');
            full.push_str(c);
            full.push('\u{200A}');
            let end = full.len();
            highlights.push((
                start..end,
                HighlightStyle {
                    color: Some(th.text_bright.into()),
                    background_color: Some(th.chip_bg.into()),
                    font_weight: Some(FontWeight::BOLD),
                    ..Default::default()
                },
            ));
        }
        InlineSpan::Italic(it) => {
            let start = full.len();
            full.push_str(it);
            let end = full.len();
            highlights.push((
                start..end,
                HighlightStyle {
                    font_style: Some(FontStyle::Italic),
                    ..Default::default()
                },
            ));
        }
        InlineSpan::Link { label, .. } => {
            let start = full.len();
            full.push_str(label);
            let end = full.len();
            highlights.push((
                start..end,
                HighlightStyle {
                    color: Some(th.accent.into()),
                    underline: Some(UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(th.accent.into()),
                        wavy: false,
                    }),
                    ..Default::default()
                },
            ));
        }
        InlineSpan::Image { .. } => {}
    }
}

fn render_inline_badge_or_img(
    app: &SupApp,
    url: &str,
    alt: &str,
    css_width: Option<u32>,
) -> AnyElement {
    let th = current_theme();
    if let Some(loaded) = app.picture(url) {
        let nat_w = (loaded.width as f32 / loaded.scale.max(0.5)).max(1.0);
        let nat_h = (loaded.height as f32 / loaded.scale.max(0.5)).max(1.0);
        // Inline badges (e.g. P1 20x20, Retrigger 85x24) sit neatly aligned with line height;
        // larger inline images scale comfortably up to 360x180pt.
        let (max_w, max_h) = if nat_h <= 36.0 {
            (css_width.map(|w| w as f32).unwrap_or(200.0), 20.0_f32)
        } else {
            (
                css_width.map(|w| w.min(360) as f32).unwrap_or(360.0),
                180.0_f32,
            )
        };
        let scale = (max_w / nat_w).min(max_h / nat_h).min(1.0);
        let disp_w = (nat_w * scale).max(14.0);
        let disp_h = (nat_h * scale).max(14.0);
        return div()
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .child(match loaded.render {
                Some(render) => img(render)
                    .w(px(disp_w))
                    .h(px(disp_h))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => div().w(px(disp_w)).h(px(disp_h)).into_any_element(),
            })
            .child(app.watch_image(url))
            .into_any_element();
    }

    // Crisp fallback micro-badge while SVG/image downloads (or if offline)
    let label = if alt.trim().is_empty() {
        "img"
    } else {
        alt.trim()
    };
    let (bg, fg) = match label.to_ascii_lowercase().as_str() {
        "p0" | "p1" | "security" => (crate::theme::with_alpha(th.red_bright, 0.20), th.red_bright),
        "p2" => (crate::theme::with_alpha(th.amber, 0.20), th.amber),
        _ => (th.chip_bg, th.text_secondary),
    };
    div()
        .relative()
        .child(app.watch_image(url))
        .flex_none()
        .h(px(18.0))
        .px(px(5.5))
        .rounded(px(4.0))
        .bg(bg)
        .flex()
        .items_center()
        .text_size(px(10.5))
        .line_height(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(label.to_string())
        .into_any_element()
}

fn render_inline_text_styled(
    app: &SupApp,
    text: &str,
    font_size: gpui::Pixels,
    line_height: gpui::Pixels,
    text_color: gpui::Rgba,
    bold: bool,
) -> AnyElement {
    let th = current_theme();
    let spans = parse_inline_cached(text);
    let has_inline_img = spans.iter().any(|s| matches!(s, InlineSpan::Image { .. }));

    if !has_inline_img {
        let mut full = String::with_capacity(text.len());
        let mut highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
        for span in spans.iter() {
            push_styled_span(span, &mut full, &mut highlights, th);
        }
        let styled = if highlights.is_empty() {
            StyledText::new(full)
        } else {
            StyledText::new(full).with_highlights(highlights)
        };
        return div()
            .w_full()
            .min_w_0()
            .text_size(font_size)
            .line_height(line_height)
            .when(bold, |s| s.font_weight(FontWeight::BOLD))
            .text_color(text_color)
            .child(styled)
            .into_any_element();
    }

    // Inline mix of styled text runs and rendered inline SVG/PNG images/badges
    let mut row = div()
        .w_full()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(5.0));

    let mut full = String::new();
    let mut highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    let flush_text = |row: gpui::Div,
                      full: &mut String,
                      highlights: &mut Vec<(std::ops::Range<usize>, HighlightStyle)>|
     -> gpui::Div {
        if full.trim().is_empty() {
            full.clear();
            highlights.clear();
            return row;
        }
        let trimmed_lead = full.len() - full.trim_start().len();
        let trimmed_tail = full.trim_end().len();
        let s = full[trimmed_lead..trimmed_tail].to_string();
        let adj: Vec<(std::ops::Range<usize>, HighlightStyle)> = highlights
            .drain(..)
            .filter_map(|(r, h)| {
                let a = r.start.saturating_sub(trimmed_lead);
                let b = r.end.saturating_sub(trimmed_lead).min(s.len());
                (a < b).then_some((a..b, h))
            })
            .collect();
        full.clear();
        let styled = if adj.is_empty() {
            StyledText::new(s)
        } else {
            StyledText::new(s).with_highlights(adj)
        };
        row.child(
            div()
                .text_size(font_size)
                .line_height(line_height)
                .when(bold, |d| d.font_weight(FontWeight::BOLD))
                .text_color(text_color)
                .child(styled),
        )
    };

    for span in spans.iter() {
        match span {
            InlineSpan::Image { url, alt, width } => {
                row = flush_text(row, &mut full, &mut highlights);
                row = row.child(render_inline_badge_or_img(app, url, alt, *width));
            }
            other => push_styled_span(other, &mut full, &mut highlights, th),
        }
    }
    row = flush_text(row, &mut full, &mut highlights);
    row.into_any_element()
}

fn render_inline_image(
    app: &SupApp,
    idx: usize,
    url: &str,
    alt: &str,
    css_width: Option<u32>,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let url_owned = url.to_string();
    match (app.image_cache.get(url), app.picture(url)) {
        (_, Some(loaded)) => {
            // Render inline images crisply in document order, bounded to fit both full view and split preview
            let max_w = css_width.map(|w| w.min(560) as f32).unwrap_or(560.0);
            let max_h = 300.0_f32;
            let nat_w = (loaded.width as f32 / loaded.scale.max(0.5)).max(1.0);
            let nat_h = (loaded.height as f32 / loaded.scale.max(0.5)).max(1.0);
            let scale = (max_w / nat_w).min(max_h / nat_h).min(1.0);
            let disp_w = (nat_w * scale).max(20.0);
            let disp_h = (nat_h * scale).max(18.0);

            let th = current_theme();
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .id(("inline-img", idx))
                        .relative()
                        .cursor_pointer()
                        .w(px(disp_w))
                        .max_w_full()
                        .aspect_ratio(disp_w / disp_h)
                        .hover(|s| s.opacity(0.95))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_gallery_at(&url_owned, cx);
                        }))
                        .child(match loaded.render {
                            Some(render) => img(render)
                                .size_full()
                                .object_fit(ObjectFit::Contain)
                                .into_any_element(),
                            None => div().size_full().into_any_element(),
                        })
                        .child(app.watch_image(url))
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .right_1()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(th.bg)
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(expand_icon(10.5, th.muted))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(th.muted)
                                        .child("Expand"),
                                )
                                .child(
                                    div()
                                        .h(px(17.0))
                                        .min_w(px(17.0))
                                        .px_1p5()
                                        .rounded_sm()
                                        .bg(th.keycap_bg)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(10.0))
                                        .line_height(px(12.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(th.muted)
                                        .child("i"),
                                ),
                        ),
                )
                .into_any_element()
        }
        (Some(ImageEntry::Failed(err)), _) => div()
            .px_3()
            .py_2()
            .bg(current_theme().bg)
            .border_1()
            .border_color(current_theme().border)
            .text_xs()
            .text_color(current_theme().muted)
            .child(format!(
                "Image unavailable ({err}){}",
                if alt.is_empty() {
                    String::new()
                } else {
                    format!(" — {alt}")
                }
            ))
            .into_any_element(),
        _ => div()
            .relative()
            .child(app.watch_image(url))
            .px_3()
            .py_2()
            .bg(current_theme().bg)
            .border_1()
            .border_color(current_theme().border)
            .text_xs()
            .text_color(current_theme().amber)
            .child(if alt.is_empty() {
                "Loading image…".to_string()
            } else {
                format!("Loading image: {alt}…")
            })
            .into_any_element(),
    }
}

fn table_cell_plain_text(cell: &str) -> String {
    let spans = parse_inline_cached(cell);
    let mut out = String::with_capacity(cell.len());
    for span in spans.iter() {
        match span {
            InlineSpan::Text(s)
            | InlineSpan::Code(s)
            | InlineSpan::Bold(s)
            | InlineSpan::BoldCode(s)
            | InlineSpan::Italic(s) => out.push_str(s),
            InlineSpan::Link { label, .. } => out.push_str(label),
            InlineSpan::Image { alt, .. } => out.push_str(alt),
        }
    }
    out
}

fn cell_has_block_image(cell: &str) -> bool {
    find_images(cell)
        .iter()
        .any(|r| !is_bot_action_image(&r.alt, &r.url) && !is_inline_badge_image(&r.alt, &r.url))
}

fn looks_like_metric(plain: &str) -> bool {
    let t = plain.trim();
    if t.is_empty() || t.chars().count() > 20 {
        return false;
    }
    let has_digit = t.bytes().any(|b| b.is_ascii_digit());
    if !has_digit {
        return false;
    }
    let first = t.chars().next().unwrap_or(' ');
    first.is_ascii_digit() || matches!(first, '+' | '-' | '−' | '$' | '~' | '<' | '>' | '≈')
}

struct TableLayout {
    col_fracs: Vec<f32>,
    table_min_w: f32,
    numeric_cols: Vec<bool>,
}

fn compute_table_layout(table: &MdTable) -> TableLayout {
    let ncol = table.headers.len().max(1);
    let mut min_ws = vec![56.0_f32; ncol];
    let mut pref_ws = vec![72.0_f32; ncol];
    let mut numeric_cols = vec![false; ncol];

    for c in 0..ncol {
        let hdr_plain = table
            .headers
            .get(c)
            .map(|h| table_cell_plain_text(h))
            .unwrap_or_default();
        let hdr_chars = hdr_plain
            .split('\u{2028}')
            .map(|l| l.trim().chars().count())
            .max()
            .unwrap_or(0);

        let mut max_line_chars = hdr_chars;
        let mut max_word_chars = hdr_plain
            .split_whitespace()
            .map(|w| w.chars().count())
            .max()
            .unwrap_or(0);
        let mut has_image = table
            .headers
            .get(c)
            .is_some_and(|h| cell_has_block_image(h));
        let mut non_empty_body = 0usize;
        let mut metric_body = 0usize;

        for row in &table.rows {
            let raw = row.get(c).map(|s| s.as_str()).unwrap_or("");
            if cell_has_block_image(raw) {
                has_image = true;
            }
            let plain = table_cell_plain_text(raw);
            let trimmed = plain.trim();
            if !trimmed.is_empty() {
                non_empty_body += 1;
                if looks_like_metric(trimmed) {
                    metric_body += 1;
                }
            }
            for seg in plain.split('\u{2028}') {
                let st = seg.trim();
                max_line_chars = max_line_chars.max(st.chars().count());
                for w in st.split_whitespace() {
                    max_word_chars = max_word_chars.max(w.chars().count());
                }
            }
        }

        let align = table.alignments.get(c).copied().unwrap_or(TableAlign::Left);
        numeric_cols[c] = align == TableAlign::Right
            || (non_empty_body > 0 && metric_body == non_empty_body && !has_image);

        if has_image {
            min_ws[c] = 220.0;
            pref_ws[c] = 320.0;
        } else {
            let hdr_w = hdr_chars as f32 * 8.2 + 28.0;
            let word_w = (max_word_chars.min(34) as f32) * 7.6 + 28.0;
            if max_line_chars <= 24 {
                let nat_w = max_line_chars as f32 * 7.8 + 28.0;
                let w = nat_w.max(hdr_w).clamp(56.0, 220.0);
                min_ws[c] = w;
                pref_ws[c] = w;
            } else {
                // Soft growth above 30 chars so long prose columns get balanced extra width
                // while wrapping cleanly across multiple lines instead of starving sibling columns.
                let soft_w = if max_line_chars <= 30 {
                    max_line_chars as f32 * 7.6 + 28.0
                } else {
                    256.0 + ((max_line_chars - 30) as f32 * 4.8)
                };
                let min_w = word_w.max(hdr_w).clamp(168.0, 260.0);
                min_ws[c] = min_w;
                pref_ws[c] = soft_w.clamp(min_w, 560.0);
            }
        }
    }

    let sum_min: f32 = min_ws.iter().sum();
    let (col_ws, table_min_w) = if sum_min > 760.0 {
        // Wide / extreme table: give every column a generous readable width and scroll the whole table.
        let ws: Vec<f32> = (0..ncol)
            .map(|c| pref_ws[c].clamp(min_ws[c], 340.0))
            .collect();
        let total: f32 = ws.iter().sum();
        (ws, total)
    } else {
        // Fits comfortably: use proportional preference weights, ensuring every column stays >= min_w
        // even when rendered in narrower containers (like split preview).
        let sum_pref: f32 = pref_ws.iter().sum::<f32>().max(1.0);
        let mut required_total = sum_min;
        for c in 0..ncol {
            let frac = pref_ws[c] / sum_pref;
            if frac > 0.001 {
                required_total = required_total.max(min_ws[c] / frac);
            }
        }
        // Keep floor sensible so normal tables never trigger horizontal scroll at normal widths
        let table_min = required_total.min(760.0).max(sum_min);
        (pref_ws, table_min)
    };

    let total: f32 = col_ws.iter().sum::<f32>().max(1.0);
    let col_fracs: Vec<f32> = col_ws.into_iter().map(|w| w / total).collect();

    TableLayout {
        col_fracs,
        table_min_w,
        numeric_cols,
    }
}

fn table_scroll_id(block_idx: usize, table: &MdTable) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    block_idx.hash(&mut h);
    table.headers.hash(&mut h);
    table.rows.len().hash(&mut h);
    if let Some(first) = table.rows.first() {
        first.hash(&mut h);
    }
    h.finish()
}

fn render_table_cell_content(
    app: &SupApp,
    cell_seed: usize,
    raw: &str,
    align: TableAlign,
    is_header: bool,
    is_numeric: bool,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let th = current_theme();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return div().into_any_element();
    }

    let font_size = if is_header {
        px(12.5)
    } else if is_numeric {
        px(12.5)
    } else {
        px(13.0)
    };
    let line_height = px(19.0);
    let text_color = if is_header { th.text_bright } else { th.text };

    let mut stack = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .when(align == TableAlign::Center, |s| s.items_center())
        .when(align == TableAlign::Right, |s| s.items_end());

    for (li, seg) in trimmed.split('\u{2028}').enumerate() {
        let seg = seg.trim();
        if seg.is_empty() {
            continue;
        }
        // Standalone block image inside a table cell (e.g. Before/After screenshot tables)
        let imgs = find_images(seg);
        let non_badge_imgs: Vec<_> = imgs
            .iter()
            .filter(|r| {
                !is_bot_action_image(&r.alt, &r.url) && !is_inline_badge_image(&r.alt, &r.url)
            })
            .collect();
        if !non_badge_imgs.is_empty() {
            let mut text_rem = seg.to_string();
            for r in imgs.iter().rev() {
                if r.end <= text_rem.len() {
                    text_rem.replace_range(r.start..r.end, "");
                }
            }
            if !text_rem.trim().is_empty() {
                let mut text_box = div()
                    .w_full()
                    .min_w_0()
                    .when(align == TableAlign::Center, |s| s.text_center())
                    .when(align == TableAlign::Right, |s| s.text_right())
                    .child(render_inline_text_styled(
                        app,
                        text_rem.trim(),
                        font_size,
                        line_height,
                        text_color,
                        is_header,
                    ));
                if is_numeric && !is_header {
                    text_box = text_box.font_family(crate::fonts::code_font_family());
                }
                stack = stack.child(text_box);
            }
            for (ii, r) in non_badge_imgs.into_iter().enumerate() {
                let clean_url = r.url.replace("&amp;", "&");
                stack = stack.child(render_inline_image(
                    app,
                    cell_seed.wrapping_mul(31).wrapping_add(li * 7 + ii),
                    &clean_url,
                    &r.alt,
                    r.width.map(|w| w.min(320)).or(Some(320)),
                    cx,
                ));
            }
            continue;
        }

        let text_box = div()
            .w_full()
            .min_w_0()
            .when(align == TableAlign::Center, |s| s.text_center())
            .when(align == TableAlign::Right, |s| s.text_right())
            .when(is_header, |s| s.font_weight(FontWeight::SEMIBOLD))
            .when(is_numeric && !is_header, |s| {
                s.font_family(crate::fonts::code_font_family())
            })
            .child(render_inline_text_styled(
                app,
                seg,
                font_size,
                line_height,
                text_color,
                is_header,
            ));
        stack = stack.child(text_box);
    }

    stack.into_any_element()
}

fn render_markdown_table(
    app: &SupApp,
    block_idx: usize,
    table: &MdTable,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let th = current_theme();
    let ncol = table.headers.len();
    if ncol == 0 {
        return div().into_any_element();
    }

    let layout = compute_table_layout(table);
    let scroll_id = table_scroll_id(block_idx, table);

    let table_bg = if th.is_dark {
        crate::theme::with_alpha(crate::theme::hex(0xffffff), 0.022)
    } else {
        crate::theme::with_alpha(crate::theme::hex(0xffffff), 0.65)
    };
    let header_bg = if th.is_dark {
        crate::theme::with_alpha(crate::theme::hex(0xffffff), 0.055)
    } else {
        crate::theme::with_alpha(crate::theme::hex(0x000000), 0.038)
    };
    let zebra_bg = if th.is_dark {
        crate::theme::with_alpha(crate::theme::hex(0xffffff), 0.020)
    } else {
        crate::theme::with_alpha(crate::theme::hex(0x000000), 0.018)
    };
    let col_sep = crate::theme::with_alpha(th.divider, 0.55);

    let mut grid = div()
        .w_full()
        .min_w(px(layout.table_min_w))
        .flex()
        .flex_col();

    let has_header = table.headers.iter().any(|h| !h.trim().is_empty());
    if has_header {
        let mut hrow = div()
            .w_full()
            .bg(header_bg)
            .flex()
            .flex_row()
            .items_stretch();
        for c in 0..ncol {
            let align = table.alignments.get(c).copied().unwrap_or(TableAlign::Left);
            let cell_seed = (scroll_id as usize).wrapping_mul(17).wrapping_add(c + 1);
            hrow = hrow.child(
                div()
                    .w(relative(layout.col_fracs[c]))
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .when(c > 0, |s| s.border_l_1().border_color(col_sep))
                    .flex()
                    .items_center()
                    .child(render_table_cell_content(
                        app,
                        cell_seed,
                        &table.headers[c],
                        align,
                        true,
                        layout.numeric_cols[c],
                        cx,
                    )),
            );
        }
        grid = grid.child(hrow);
    }

    for (ri, row) in table.rows.iter().enumerate() {
        let mut brow = div()
            .w_full()
            .when(has_header || ri > 0, |s| {
                s.border_t_1().border_color(if ri == 0 && has_header {
                    th.border
                } else {
                    th.divider
                })
            })
            .when(ri % 2 == 1, |s| s.bg(zebra_bg))
            .flex()
            .flex_row()
            .items_stretch();

        for c in 0..ncol {
            let align = table.alignments.get(c).copied().unwrap_or(TableAlign::Left);
            let raw = row.get(c).map(|s| s.as_str()).unwrap_or("");
            let cell_seed = (scroll_id as usize)
                .wrapping_mul(31)
                .wrapping_add((ri + 1) * 97 + c);
            brow = brow.child(
                div()
                    .w(relative(layout.col_fracs[c]))
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .when(c > 0, |s| s.border_l_1().border_color(col_sep))
                    .flex()
                    .items_start()
                    .child(render_table_cell_content(
                        app,
                        cell_seed,
                        raw,
                        align,
                        false,
                        layout.numeric_cols[c],
                        cx,
                    )),
            );
        }
        grid = grid.child(brow);
    }

    // Crisp outer frame stays anchored while the whole table smoothly scrolls horizontally if wide
    div()
        .w_full()
        .my_1p5()
        .rounded(px(10.0))
        .overflow_hidden()
        .bg(table_bg)
        .border_1()
        .border_color(th.border)
        .child(
            div()
                .id(("md-table", scroll_id as usize))
                .w_full()
                .overflow_x_scroll()
                .child(grid),
        )
        .into_any_element()
}

fn render_commits_tab(
    app: &SupApp,
    detail: Option<&PrDetail>,
    loading: bool,
    err: Option<&str>,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    if let Some(e) = err
        && detail.is_none()
    {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(current_theme().red_bright)
            .child(format!("Error: {e}"))
            .into_any_element();
    }
    let Some(d) = detail else {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(current_theme().amber)
            // Blank while loading: text here only flickers in and out.
            .when(!loading, |el| el.child("No commits loaded."))
            .into_any_element();
    };
    if d.all_commits.nodes.is_empty() {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(current_theme().muted)
            .child("No commits loaded. Press R to reload.")
            .into_any_element();
    }

    let scroll_handle = app
        .detail
        .as_ref()
        .map(|v| v.commits_scroll.clone())
        .unwrap_or_default();

    let t = current_theme();
    let mut content = div().w_full().max_w(px(920.0)).flex().flex_col().gap_5();
    let commits = &d.all_commits.nodes;
    let mut i = 0;
    while i < commits.len() {
        let day = commits[i]
            .commit
            .committed_date
            .map(|t| t.with_timezone(&Local).format("%b %-d, %Y").to_string())
            .unwrap_or_else(|| "Unknown date".to_string());
        let mut j = i + 1;
        while j < commits.len() {
            let next_day = commits[j]
                .commit
                .committed_date
                .map(|t| t.with_timezone(&Local).format("%b %-d, %Y").to_string())
                .unwrap_or_else(|| "Unknown date".to_string());
            if next_day != day {
                break;
            }
            j += 1;
        }

        let group_count = j - i;
        let mut rows_inner = div()
            .relative()
            .w_full()
            .rounded(px(13.0))
            .overflow_hidden()
            .flex()
            .flex_col();

        for (k, c) in commits[i..j].iter().enumerate() {
            let check_dot = c.commit.status_check_rollup.as_ref().map(|r| {
                let col = match check_state(&r.state) {
                    1 => t.green_bright,
                    -1 => t.red_bright,
                    _ => t.amber,
                };
                div()
                    .w(px(7.0))
                    .h(px(7.0))
                    .rounded_full()
                    .flex_none()
                    .bg(col)
            });
            let sha = c.commit.abbreviated_oid.clone();
            let sha_for_copy = sha.clone();
            let row_idx = i + k;
            if k > 0 {
                rows_inner = rows_inner.child(div().mx_4().h(px(1.0)).bg(t.divider));
            }
            rows_inner = rows_inner.child(
                div()
                    .id(("commit-row", row_idx))
                    .px_4()
                    .py_3()
                    .hover(move |h| h.bg(t.row_hover_bg()))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(t.text_bright)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(c.commit.message_headline.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(t.muted)
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(t.text_secondary)
                                            .child(c.author_name().to_string()),
                                    )
                                    .child(div().text_color(t.faint).child("·"))
                                    .child(format!(
                                        "committed {}",
                                        rel_time(c.commit.committed_date)
                                    ))
                                    .children(check_dot),
                            ),
                    )
                    .child(
                        div()
                            .id(("commit-sha", row_idx))
                            .relative()
                            .cursor_pointer()
                            .flex_none()
                            .h(px(24.0))
                            .px_2p5()
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(squircle_surface(8.0, t.chrome_surface(), t.border, None))
                            .hover(move |h| h.bg(t.surface_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    sha_for_copy.clone(),
                                ));
                                this.action_status = Some(format!("Copied {sha_for_copy}"));
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .relative()
                                    .text_size(px(11.5))
                                    .font_family(crate::fonts::code_font_family())
                                    .text_color(t.text_secondary)
                                    .child(sha),
                            ),
                    ),
            );
        }

        let day_card = div()
            .relative()
            .w_full()
            .rounded(px(14.0))
            .child(squircle_surface(
                14.0,
                t.surface,
                t.border,
                Some(t.row_top_highlight()),
            ))
            .child(rows_inner);

        content = content.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .pl_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t.muted)
                                .child(format!("Commits on {day}")),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(t.faint)
                                .child(format!("· {group_count}")),
                        ),
                )
                .child(day_card),
        );
        i = j;
    }

    div()
        .id("pr-commits-scroll")
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .track_scroll(&scroll_handle)
        .child(
            div().w_full().flex().justify_center().child(
                div()
                    .w_full()
                    .max_w(px(PR_CONTAINER_MAX_W))
                    .px_6()
                    .py_5()
                    .child(content),
            ),
        )
        .into_any_element()
}

fn render_checks_tab(
    app: &SupApp,
    pr: &PR,
    detail: Option<&PrDetail>,
    loading: bool,
    err: Option<&str>,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    if let Some(e) = err
        && detail.is_none()
    {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(current_theme().red_bright)
            .child(format!("Error: {e}"))
            .into_any_element();
    }
    let Some(d) = detail else {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(current_theme().amber)
            // Blank while loading: text here only flickers in and out.
            .when(!loading, |el| el.child("No checks loaded."))
            .into_any_element();
    };

    let raw_checks = d.checks();
    let awaiting = render_awaiting_approval_row(app, pr, d, true, cx);
    if raw_checks.is_empty() && awaiting.is_none() {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(current_theme().muted)
            .child("No checks reported on the latest commit.")
            .into_any_element();
    }

    let mut checks: Vec<&CheckContext> = raw_checks.iter().collect();
    checks.sort_by_key(|c| match check_state(&c.result()) {
        -1 => 0,
        0 => 1,
        _ => 2,
    });
    let (passed, failed, pending) = count_pr_checks(d);
    let (title, summary_color) = if failed > 0 {
        (
            "Some checks were not successful",
            current_theme().red_bright,
        )
    } else if pending > 0 {
        ("Some checks haven't completed yet", current_theme().amber)
    } else {
        ("All checks have passed", current_theme().green_bright)
    };
    let mut parts = Vec::new();
    if failed > 0 {
        parts.push(format!("{failed} failing"));
    }
    if pending > 0 {
        parts.push(format!("{pending} pending"));
    }
    if passed > 0 {
        parts.push(format!("{passed} successful"));
    }

    let scroll_handle = app
        .detail
        .as_ref()
        .map(|v| v.checks_scroll.clone())
        .unwrap_or_default();

    let t = current_theme();
    let mut inner = div()
        .relative()
        .w_full()
        .rounded(px(13.0))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(t.divider)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2p5()
                        .child(div().w(px(8.0)).h(px(8.0)).rounded_full().bg(summary_color))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(t.text_bright)
                                .child(title),
                        ),
                )
                .child(div().text_xs().text_color(t.muted).child(parts.join(", "))),
        );

    let has_awaiting = awaiting.is_some();
    if let Some(row) = awaiting {
        inner = inner.child(
            div()
                .px_4()
                .py_2p5()
                .flex()
                .items_center()
                .gap_2p5()
                .child(
                    div()
                        .w(px(7.0))
                        .h(px(7.0))
                        .flex_none()
                        .rounded_full()
                        .bg(t.amber),
                )
                .child(row),
        );
    }
    for (i, c) in checks.iter().enumerate() {
        let res = c.result();
        let dot = match check_state(&res) {
            1 => t.green_bright,
            -1 => t.red_bright,
            _ => t.amber,
        };
        if i > 0 || has_awaiting {
            inner = inner.child(div().mx_4().h(px(1.0)).bg(t.divider));
        }
        inner = inner.child(
            div()
                .px_4()
                .py_2p5()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2p5()
                        .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(dot))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(t.text)
                                .child(c.display_name()),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(dot)
                        .child(check_result_label(&res)),
                ),
        );
    }

    let card = div()
        .relative()
        .w_full()
        .max_w(px(920.0))
        .rounded(px(14.0))
        .child(squircle_surface(
            14.0,
            t.surface,
            t.border,
            Some(t.row_top_highlight()),
        ))
        .child(inner);

    div()
        .id("pr-checks-scroll")
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .track_scroll(&scroll_handle)
        .child(
            div().w_full().flex().justify_center().child(
                div()
                    .w_full()
                    .max_w(px(PR_CONTAINER_MAX_W))
                    .px_6()
                    .py_5()
                    .child(card),
            ),
        )
        .into_any_element()
}

fn render_gallery_modal(
    app: &SupApp,
    gallery: &GalleryState,
    cx: &mut Context<SupApp>,
) -> AnyElement {
    let total = gallery.images.len();
    let (key, alt) = gallery
        .images
        .get(gallery.index)
        .cloned()
        .unwrap_or_default();

    let content = match (app.image_cache.get(&key), app.picture(&key)) {
        (_, Some(loaded)) => {
            let max_w = 1040.0_f32;
            let max_h = 640.0_f32;
            let scale = (max_w / loaded.width as f32)
                .min(max_h / loaded.height as f32)
                .min(1.0);
            let w = (loaded.width as f32 * scale).max(120.0);
            let h = (loaded.height as f32 * scale).max(80.0);
            // A direct flex child: wrapped in a box, the image lands a fraction of a pixel off.
            match loaded.render {
                Some(render) => img(render)
                    .w(px(w))
                    .h(px(h))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => div().w(px(w)).h(px(h)).into_any_element(),
            }
        }
        (Some(ImageEntry::Failed(e)), _) => div()
            .p_6()
            .text_sm()
            .text_color(current_theme().red_bright)
            .child(format!("Could not load image: {e}"))
            .into_any_element(),
        _ => div()
            .p_6()
            .text_sm()
            .text_color(current_theme().amber)
            .child("Loading full-resolution image…")
            .into_any_element(),
    };

    div()
        .id("gallery-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .bg(current_theme().modal_backdrop())
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(v) = this.detail.as_mut() {
                v.gallery = None;
                cx.notify();
            }
        }))
        .child(
            div()
                .id("gallery-card")
                .relative()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, _, cx| cx.stop_propagation())
                .p_4()
                .rounded(px(20.0))
                .shadow(current_theme().modal_shadow())
                .flex()
                .flex_col()
                .gap_3()
                .child(squircle_surface(
                    20.0,
                    current_theme().modal_surface,
                    current_theme().border_strong,
                    Some(current_theme().pane_top_highlight()),
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(current_theme().text_bright)
                                .child(if alt.is_empty() {
                                    "Image Preview".to_string()
                                } else {
                                    alt
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_xs()
                                .text_color(current_theme().muted)
                                .when(total > 1, |s| {
                                    s.child(format!("{} / {}", gallery.index + 1, total))
                                })
                                .child("Esc to close"),
                        ),
                )
                .child(
                    div()
                        .overflow_hidden()
                        .bg(current_theme().bg)
                        .p_2()
                        .flex()
                        .items_center()
                        .justify_center()
                        .relative()
                        .child(content)
                        .child(app.watch_image(&key)),
                ),
        )
        .into_any_element()
}

/// Statuses for work still running end in an ellipsis.
pub fn in_progress(status: &str) -> bool {
    status.ends_with('…')
}

fn render_pr_footer(app: &SupApp, tab: PrTab, search: Option<&DetailSearch>) -> AnyElement {
    let t = current_theme();
    let left = if let Some(status) = &app.action_status {
        let is_err = status.starts_with("Error");
        let fg = if is_err { t.red_bright } else { t.blue };
        div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(if is_err {
                x_icon(11.0, fg).into_any_element()
            } else if in_progress(status) {
                spinner_icon("pr-ftr-status-spin", 12.0, fg).into_any_element()
            } else {
                check_icon(11.0, fg).into_any_element()
            })
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(status.clone()),
            )
    } else if let Some(s) = search {
        div()
            .text_size(px(12.0))
            .text_color(t.text_secondary)
            .child(format!("Searching: \"{}\"", s.input.as_str()))
    } else {
        div()
    };
    let has_images = app
        .detail
        .as_ref()
        .and_then(|v| v.detail.as_ref())
        .is_some_and(|d| parse_markdown_cached(&d.body).has_images);
    let pairs: Vec<(&'static str, &'static str)> = if tab == PrTab::Files {
        vec![
            ("Layout", "s"),
            ("Thread", "n"),
            ("Commands", "⌘K"),
            ("Back", "Esc"),
        ]
    } else if has_images {
        vec![("Images", "i"), ("Commands", "⌘K"), ("Back", "Esc")]
    } else {
        vec![("Commands", "⌘K"), ("Back", "Esc")]
    };

    let mut right = div().flex().flex_row().items_center().gap_3p5();
    for (desc, k) in pairs {
        right = right.child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .line_height(px(14.0))
                        .text_color(t.faint)
                        .child(desc),
                )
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
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t.muted)
                                .child(k),
                        ),
                ),
        );
    }

    let is_glass = crate::theme::current_material().is_glass();
    div()
        .w_full()
        .h(px(32.0))
        .px(if is_glass { px(16.0) } else { px(24.0) })
        .bg(t.footer_bg())
        .when(!is_glass, |s| s.border_t_1().border_color(t.border))
        .flex()
        .items_center()
        .justify_between()
        .child(left)
        .child(right)
        .into_any_element()
}

pub fn check_state(result: &str) -> i8 {
    match result {
        "SUCCESS" | "NEUTRAL" | "SKIPPED" => 1,
        "FAILURE" | "ERROR" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED" | "STARTUP_FAILURE" => {
            -1
        }
        _ => 0,
    }
}

pub fn count_checks(checks: &[CheckContext]) -> (usize, usize, usize) {
    let (mut passed, mut failed, mut pending) = (0, 0, 0);
    for c in checks {
        match check_state(&c.result()) {
            1 => passed += 1,
            -1 => failed += 1,
            _ => pending += 1,
        }
    }
    (passed, failed, pending)
}

/// Check counts for the PR, with runs held for approval counted as pending.
fn count_pr_checks(d: &PrDetail) -> (usize, usize, usize) {
    let (passed, failed, pending) = count_checks(d.checks());
    (passed, failed, pending + d.runs_awaiting_approval().len())
}

fn check_result_label(result: &str) -> String {
    match result {
        "SUCCESS" => "Successful".into(),
        "SKIPPED" => "Skipped".into(),
        "NEUTRAL" => "Neutral".into(),
        "FAILURE" | "ERROR" => "Failing".into(),
        "CANCELLED" => "Cancelled".into(),
        "TIMED_OUT" => "Timed out".into(),
        "IN_PROGRESS" => "In progress".into(),
        "QUEUED" | "PENDING" | "EXPECTED" | "WAITING" | "REQUESTED" => "Queued".into(),
        other => other.to_lowercase(),
    }
}

pub fn latest_review_states(d: &PrDetail) -> (HashMap<String, String>, Vec<String>) {
    let mut latest: HashMap<String, String> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let author = login(&d.author);
    for r in &d.reviews.nodes {
        let reviewer = login(&r.author);
        if reviewer.is_empty() || reviewer == author || r.state == "PENDING" {
            continue;
        }
        if !latest.contains_key(reviewer) {
            order.push(reviewer.to_string());
        }
        let prev = latest.get(reviewer).map(String::as_str).unwrap_or("");
        if r.state != "COMMENTED" || prev.is_empty() || prev == "COMMENTED" {
            latest.insert(reviewer.to_string(), r.state.clone());
        }
    }
    (latest, order)
}

fn requested_reviewers(pr: &PR, d: &PrDetail) -> Vec<String> {
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    for rr in &d.review_requests.nodes {
        let name = rr.name();
        if !name.is_empty() && seen.insert(name.to_string()) {
            names.push(name.to_string());
        }
    }
    if names.is_empty() {
        for n in get_requested_reviewer_names(pr).split_whitespace() {
            if seen.insert(n.to_string()) {
                names.push(n.to_string());
            }
        }
    }
    names
}

fn plural(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}
