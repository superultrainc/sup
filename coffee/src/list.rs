//! The PR list: top bar, table, preview pane, footer, and the empty, loading and sign-in states.

use coffee::*;

use crate::app::{Act, SignIn, SupApp, theme};
use crate::github::classify_gh_error;
use crate::model::{PR, StatusKind, get_reviewer, status_kind};
use crate::sort::SortColumn;
use crate::theme::current_material;
use crate::widgets::*;

pub const ROW_H: f32 = 38.0;
const PREVIEW_MIN_W: f32 = 360.0;
const LIST_MIN_W: f32 = 640.0;

#[derive(Clone, Copy)]
struct Cols {
    author: bool,
    reviewer: bool,
    branch: bool,
    size: bool,
}

pub fn row_kind(app: &SupApp, pr: &PR) -> StatusKind {
    if app.merging.contains(&pr.key()) {
        StatusKind::Merging
    } else {
        status_kind(pr)
    }
}

/// The preview pane's width, or 0 when it is off.
pub fn preview_width(app: &SupApp, win: f32) -> f32 {
    if !app.preview || app.filtered.is_empty() {
        return 0.0;
    }
    let default = (win * 0.42).clamp(420.0, 620.0).min(win);
    // The default stays reachable in windows too narrow for the list's minimum.
    let max = (win - LIST_MIN_W).max(default);
    app.preview_w
        .map_or(default, |w| w.clamp(PREVIEW_MIN_W, max))
}

fn preview_width_path() -> std::path::PathBuf {
    crate::github::cache_dir().join("preview-width")
}

pub fn load_preview_width() -> Option<f32> {
    let text = std::fs::read_to_string(preview_width_path()).ok()?;
    text.trim().parse::<f32>().ok().filter(|w| w.is_finite())
}

fn save_preview_width(w: Option<f32>) {
    let path = preview_width_path();
    let _ = match w {
        Some(w) => std::fs::write(path, format!("{w:.0}")),
        None => std::fs::remove_file(path),
    };
}

/// An unseen strip over the preview's edge: drag to resize, double-click for the default.
fn divider(preview: f32, win: f32) -> Node {
    stack()
        .key("preview-edge")
        .absolute()
        .top(0)
        .bottom(0)
        .right(preview - 5.0)
        .w(9)
        .cursor(Cursor::ResizeX)
        .on_drag(move |this: &mut SupApp, e, _| {
            this.preview_w = Some(win - e.window_pos.x);
            if e.phase == Phase::Ended {
                // Keep what is on screen, so a drag past a limit doesn't come back in a bigger window.
                this.preview_w = Some(preview_width(this, win));
                save_preview_width(this.preview_w);
            }
        })
        .on_click(|this: &mut SupApp, e, _| {
            if e.clicks == 2 {
                this.preview_w = None;
                save_preview_width(None);
            }
        })
}

pub fn render(app: &mut SupApp, size: Size, _cx: &mut Cx) -> Node {
    let t = theme();
    let preview = preview_width(app, size.w);
    let narrow = preview > 0.0;
    let cols = Cols {
        author: size.w - preview >= 860.0 || (narrow && size.w - preview >= 765.0),
        reviewer: !narrow && size.w >= 1020.0,
        branch: !narrow && size.w >= 1480.0,
        size: size.w >= 760.0,
    };
    let body = if app.filtered.is_empty() {
        empty(app)
    } else {
        let rows = list(app.filtered.len())
            .key("list")
            .w_full()
            .grow()
            .indicators()
            .item_height(ROW_H)
            .item(move |this: &SupApp, i| table_row(this, i, cols));
        let table = col().h_full().grow().child(header(app, cols)).child(rows);
        let pane = narrow.then(|| {
            col()
                .w(preview)
                .h_full()
                .bg(t.pane_bg())
                .border_l(1.0, t.border)
                .child(crate::conversation::preview(app, preview))
        });
        let body = stack()
            .w_full()
            .grow()
            .min_h(0)
            .child(row().size_full().child(table).child(pane));
        if narrow {
            body.child(divider(preview, size.w))
        } else {
            body
        }
    };
    col()
        .size_full()
        .child(top_bar(app, size.w))
        .child(body)
        .child(list_footer(app))
}

fn top_bar(app: &SupApp, w: f32) -> Node {
    let t = theme();
    let glass = current_material().is_glass();
    let who = &app.filter.author_filter;
    let mine = !app.user.is_empty() && *who == format!("!{}", app.user);
    let reviews = !app.user.is_empty() && *who == format!("@{}", app.user);
    let segs = segmented(
        &[
            ("All", !mine && !reviews, Act::ShowAll),
            ("Mine", mine, Act::ToggleMyPrs),
            ("Reviews", reviews, Act::ToggleMyReviews),
        ],
        68.0,
        24.0,
    );
    let search = row()
        .w(228)
        .h(30)
        .px(11)
        .gap(7)
        .rounded(9.5)
        .items_center()
        .bg(t.control_bg())
        .border(1.0, t.border)
        .child(symbol("magnifyingglass").size(11).color(t.muted))
        .child(
            input(&app.filter.filter_text)
                .key("search")
                .grow()
                .size(12.5)
                .color(t.text_bright)
                .placeholder("Search")
                .on_change(|this: &mut SupApp, e, cx| {
                    this.filter.filter_text = e.text.to_string();
                    this.refilter(false, cx);
                }),
        )
        .child(keycap("/"));
    let mut chips = row().gap(6).items_center();
    // The segments and the search field already show their part of the filter.
    let labels = app.filter.active_labels();
    let shown = labels
        .iter()
        .filter(|l| !l.is_empty() && *l != who && **l != app.filter.filter_text);
    for l in shown {
        chips = chips.child(
            click(
                row()
                    .h(24)
                    .px(9)
                    .gap(6)
                    .rounded(7)
                    .items_center()
                    .bg(t.chip_bg)
                    .child(text(l).size(11.5).color(t.filter).max_w(180).truncate())
                    .child(symbol("xmark").size(8).color(t.muted)),
                Act::ClearFilters,
            )
            .tooltip("Clear filters"),
        );
    }
    stack()
        .w_full()
        .h(50)
        .titlebar_drag()
        .border_b(1.0, if glass { Color::TRANSPARENT } else { t.border })
        .child(
            row()
                .size_full()
                .items_center()
                .justify_center()
                .passthrough()
                .child(logo(33.0).mt(1.5)),
        )
        .child(
            row()
                .size_full()
                .pl(88)
                .pr(if glass { 12 } else { 24 })
                .items_center()
                .justify_between()
                .child(
                    row()
                        .gap(10)
                        .items_center()
                        .child(segs)
                        .when(w > 1000.0, |n| n.child(chips)),
                )
                .child(search),
        )
}

fn cell(w: f32) -> Node {
    row().w(w).shrink(0.0).items_center()
}

fn header(app: &SupApp, cols: Cols) -> Node {
    let t = theme();
    let head = |c: SortColumn, n: Node| {
        let on = app.sort.by == c;
        let label = app.sort.header_label(c.header());
        let label = if on { label } else { c.header().to_string() };
        click(n, Act::SortBy(c))
            .hover(move |n| n.color(t.text_bright))
            .child(
                text(label)
                    .size(10.5)
                    .weight(600)
                    .tracking(0.4)
                    .color(if on { t.text_bright } else { t.muted })
                    .lines(1),
            )
    };
    row()
        .w_full()
        .h(34)
        .shrink(0.0)
        .px(24)
        .gap(16)
        .items_center()
        .border_b(1.0, t.border)
        .child(head(SortColumn::Status, cell(94.0)))
        .child(head(SortColumn::Repo, cell(132.0)))
        .child(head(SortColumn::Number, cell(56.0).justify_end()))
        .child(head(
            SortColumn::Title,
            row().grow().min_w(120).items_center(),
        ))
        .when(cols.author, |n| {
            n.child(head(SortColumn::Author, cell(112.0)))
        })
        .when(cols.reviewer, |n| {
            n.child(head(SortColumn::Reviewer, cell(128.0)))
        })
        .when(cols.branch, |n| {
            n.child(head(SortColumn::Branch, cell(176.0)))
        })
        .when(cols.size, |n| {
            n.child(head(SortColumn::Size, cell(98.0).justify_end()))
        })
}

fn table_row(app: &SupApp, i: usize, cols: Cols) -> Node {
    let t = theme();
    let Some(pr) = app.filtered.get(i) else {
        return row();
    };
    let on = i == app.cursor;
    let kind = row_kind(app, pr);
    let side = if on { t.text_secondary } else { t.muted };
    let cell_text = |s: &str, c: Color| text(s).size(12.5).color(c).truncate().max_w_full();
    let n = row()
        .key(pr.key())
        .w_full()
        .h(ROW_H)
        .px(24)
        .gap(16)
        .items_center()
        .border_b(1.0, t.divider)
        .cursor(Cursor::Pointer);
    let n = if on {
        fill(n, &t.row_selected_fill())
    } else {
        n.hover(move |n| n.bg(t.row_hover_bg()))
    };
    n.on_click(move |this: &mut SupApp, e, cx| {
        let act = if this.preview && e.clicks < 2 {
            Act::Select(i)
        } else {
            Act::OpenRow(i)
        };
        this.run(act, cx);
    })
    .on_right_click(move |this: &mut SupApp, _, cx| {
        this.select(i, cx);
        this.pr_menu(cx);
    })
    .child(cell(94.0).child(cell_text(kind.label(), t.status_color(kind)).size(12.5)))
    .child(cell(132.0).child(cell_text(&pr.repository.name, side)))
    .child(cell(56.0).justify_end().child(cell_text(
        &format!("#{}", pr.number),
        if on { t.text } else { t.faint },
    )))
    .child(
        row().grow().min_w(120).items_center().child(
            text(&pr.title)
                .size(13.5)
                .color(if on { t.text_bright } else { t.text })
                .truncate()
                .max_w_full(),
        ),
    )
    .when(cols.author, |n| {
        n.child(cell(112.0).child(cell_text(pr.author_login(), side)))
    })
    .when(cols.reviewer, |n| {
        n.child(cell(128.0).child(cell_text(get_reviewer(pr), side)))
    })
    .when(cols.branch, |n| {
        n.child(cell(176.0).child(cell_text(&pr.head_ref_name, t.faint).size(11.5)))
    })
    .when(cols.size, |n| {
        let num = |s: String, w: f32, c: Color| {
            cell(w)
                .justify_end()
                .child(text(s).size(12).color(c).lines(1))
        };
        let (add, del) = match pr.partial {
            true => (String::new(), String::new()),
            false => (format!("+{}", pr.additions), format!("−{}", pr.deletions)),
        };
        n.child(
            cell(98.0)
                .gap(6)
                .child(num(add, 48.0, t.green_bright))
                .child(num(del, 44.0, t.red_bright)),
        )
    })
}

trait MaxFull {
    fn max_w_full(self) -> Node;
}
impl MaxFull for Node {
    /// Lets a long text give way instead of pushing its cell wider.
    fn max_w_full(self) -> Node {
        self.shrink(1.0).min_w(0)
    }
}

fn list_footer(app: &SupApp) -> Node {
    let t = theme();
    let (total, shown) = (app.prs.len(), app.filtered.len());
    let count = match (shown == total, total) {
        (false, _) => format!("{shown} / {total} PRs"),
        (_, 1) => "1 PR".into(),
        _ => format!("{total} PRs"),
    };
    let orgs = match (app.demo, app.mine) {
        (true, _) => "kestrel-labs, kestrel-infra · demo".into(),
        (_, true) => format!("@{}", app.user),
        _ => app.orgs.join(", "),
    };
    let small = |s: &str, c: Color| text(s).size(11.5).color(c).lines(1);
    let arrow = if app.sort.reverse { " ↑" } else { "" };
    let sorted = format!("Sorted by {}{arrow}", app.sort.by.name());
    let mut left = row()
        .items_center()
        .gap(8)
        .shrink(1.0)
        .child(small(&count, t.muted));
    if !orgs.is_empty() {
        left = left
            .child(small("·", t.faint))
            .child(small(&orgs, t.faint).max_w(280).truncate());
    }
    left = left
        .child(small("·", t.faint))
        .child(small(&sorted, t.faint));
    if let Some(status) = status_line(app) {
        left = left.child(small("·", t.faint)).child(status);
    } else if app.refreshing {
        left = left.child(spinner(12.0, t.amber));
    } else if app.warm_in_flight > 0 {
        let done = format!("{}/{}", app.warm_done.min(app.warm_total), app.warm_total);
        left = left
            .child(spinner(11.0, t.muted))
            .child(small(&done, t.faint).font(crate::fonts::code()));
    }
    let right = row()
        .items_center()
        .gap(10)
        .child(
            click(
                row()
                    .gap(5)
                    .items_center()
                    .child(symbol("bubble.left").size(9).color(t.muted)),
                Act::Feedback,
            )
            .child(text("Feedback").size(11.5).color(t.muted)),
        )
        .child(small("·", t.faint))
        .child(hint("Commands", "⌘K", Some(Act::Palette)))
        .child(hint("Preview", "Space", Some(Act::TogglePreview)))
        .child(hint("Shortcuts", "?", Some(Act::Help)));
    footer(left, right)
}

fn empty(app: &SupApp) -> Node {
    let t = theme();
    let mid = col()
        .w_full()
        .grow()
        .items_center()
        .justify_center()
        .gap(12);
    let line = |s: &str, c: Color| text(s).size(13).color(c).max_w(520).text_center();
    if let Some(s) = &app.sign_in {
        return sign_in(mid, s);
    }
    if let Some(e) = &app.error {
        if e.starts_with("not signed in") || classify_gh_error(e).is_some() {
            return mid
                .child(text("Sign in to GitHub").size(20).weight(600).color(t.text_bright))
                .child(line(
                    "Connect your GitHub account in your browser to view, review, and merge pull requests.",
                    t.muted,
                ))
                .child(pill(&t.glass_accent_pill(), "Sign in with GitHub", 36.0, Act::SignIn).mt(8))
                .child(
                    click(text("Already signed in with gh? Retry (R)").size(12).color(t.faint), Act::Refresh)
                        .hover(move |n| n.color(t.text)),
                );
        }
        return mid
            .child(
                symbol("exclamationmark.triangle")
                    .size(22)
                    .color(t.red_bright),
            )
            .child(line(e, t.text))
            .child(plain_button("Try Again", 30.0, Act::Refresh).mt(6));
    }
    if app.loading || (app.prs.is_empty() && app.refreshing) {
        return mid
            .child(spinner(18.0, t.muted))
            .child(line("Loading pull requests…", t.muted));
    }
    if app.prs.is_empty() {
        return mid.child(line("No open pull requests", t.muted));
    }
    mid.child(line("No pull requests match the current filter", t.muted))
        .child(plain_button("Clear Filters", 30.0, Act::ClearFilters))
}

fn sign_in(mid: Node, s: &SignIn) -> Node {
    let t = theme();
    let small = |s: &str| text(s).size(13).color(t.muted).max_w(440).text_center();
    match s {
        SignIn::Requesting => mid
            .child(spinner(16.0, t.blue))
            .child(small("Connecting to GitHub…")),
        SignIn::Failed(e) => mid
            .child(
                text(e)
                    .size(13)
                    .color(t.red_bright)
                    .max_w(440)
                    .text_center(),
            )
            .child(
                pill(
                    &t.glass_accent_pill(),
                    "Sign in with GitHub",
                    36.0,
                    Act::SignIn,
                )
                .mt(8),
            ),
        SignIn::Waiting { code, uri } => mid
            .child(
                text("Enter this code on GitHub")
                    .size(20)
                    .weight(600)
                    .color(t.text_bright),
            )
            .child(small(
                "Paste this code at github.com/login/device to finish signing in.",
            ))
            .child(
                click(
                    row()
                        .px(22)
                        .h(56)
                        .rounded(12)
                        .items_center()
                        .bg(t.surface)
                        .border(1.0, t.border_strong)
                        .child(
                            text(code)
                                .size(26)
                                .weight(600)
                                .mono()
                                .tracking(3.0)
                                .color(t.text_bright),
                        ),
                    Act::Copy(code.clone(), "Copied code to clipboard"),
                )
                .hover(move |n| n.bg(t.surface_hover)),
            )
            .child(text("Click code to copy").size(11.5).color(t.faint))
            .child(
                row()
                    .gap(8)
                    .items_center()
                    .child(spinner(12.0, t.blue))
                    .child(small("Waiting for browser…")),
            )
            .child(
                row()
                    .gap(10)
                    .mt(6)
                    .child(plain_button(
                        "Open GitHub in Browser",
                        32.0,
                        Act::Url(uri.clone()),
                    ))
                    .child(plain_button("Cancel", 32.0, Act::CancelSignIn)),
            ),
    }
}
