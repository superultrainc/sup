//! An open PR: top bar, title, tabs, Commits and Checks, footer and the image gallery.

use coffee::*;

use crate::app::{Act, PrTab, SupApp, theme};
use crate::conversation::{card, check_state, count_checks, plural, rel_time};
use crate::images::ImageState;
use crate::modals::MergeState;
use crate::model::PrDetail;
use crate::open_in::OpenIn;
use crate::piece::{Look, Piece, rows, span, ui};
use crate::theme::current_material;
use crate::widgets::*;

pub const MAX_W: f32 = 1280.0;
pub const SIDEBAR_W: f32 = 280.0;

pub fn render(app: &mut SupApp, size: Size, cx: &mut Cx) -> Node {
    let tab = app.detail.as_ref().map_or(PrTab::Conversation, |v| v.tab);
    // First: laying it out can change what Find found, which the header counts.
    let body = match tab {
        PrTab::Conversation => crate::conversation::tab(app, size.w),
        PrTab::Files => crate::diff::tab(app, size, cx),
        PrTab::Commits | PrTab::Checks => cards(app, tab, size.w),
    };
    col()
        .size_full()
        .child(top_bar(app))
        .child(header(app, size.w))
        .child(body)
        .child(pr_footer(app, tab))
}

fn top_bar(app: &SupApp) -> Node {
    let t = theme();
    let Some(v) = app.open() else { return stack() };
    let pr = &v.pr;
    let glass = current_material().is_glass();
    let back = row()
        .gap(7)
        .items_center()
        .child(
            icon_button(
                "back",
                symbol("arrow.left").size(12).color(t.muted),
                "Back",
                Act::ClosePr,
            )
            .w(28)
            .h(28),
        )
        .child(text(pr.slug()).size(13).color(t.muted).lines(1))
        .child(
            text(format!("#{}", pr.number))
                .size(14.5)
                .weight(600)
                .color(t.text_bright)
                .lines(1),
        );
    let mut right = row().gap(8).items_center();
    if let Some(m) = merge_button(app) {
        right = right.child(m);
    }
    if !OpenIn::installed().is_empty() {
        let icon = symbol("apple.terminal").size(14).color(t.muted);
        let b = icon_button(
            "open-in",
            icon,
            "Open in a terminal or agent",
            Act::OpenIn(None),
        );
        right =
            right.child(b.on_right_click(|this: &mut SupApp, _, cx| this.run(Act::OpenInMenu, cx)));
    }
    right = right.child(icon_button(
        "github",
        github_mark(18.0, t.muted),
        "Open on GitHub",
        Act::Browser,
    ));
    stack()
        .w_full()
        .h(50)
        .shrink(0.0)
        .titlebar_drag()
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
                .pl(94)
                .pr(if glass { 12 } else { 24 })
                .items_center()
                .justify_between()
                .child(back)
                .child(right),
        )
}

fn merge_button(app: &SupApp) -> Option<Node> {
    let t = theme();
    let v = app.open()?;
    let d = v.detail.as_deref()?;
    let note = |s: &str, c: Color| {
        Some(
            row()
                .h(30)
                .px(14)
                .rounded(9.5)
                .items_center()
                .bg(t.chip_bg)
                .child(text(s).size(13).color(c)),
        )
    };
    match d.state.as_str() {
        "MERGED" => return note("Merged", t.purple),
        "CLOSED" => return note("Closed", t.red_bright),
        _ => {}
    }
    if app.merging.contains(&v.pr.key()) {
        return Some(
            row()
                .h(30)
                .px(14)
                .gap(7)
                .rounded(9.5)
                .items_center()
                .bg(t.chip_bg)
                .child(spinner(11.0, t.accent))
                .child(text("Merging…").size(13).color(t.text)),
        );
    }
    if d.is_draft {
        return Some(plain_button("Ready for review", 30.0, Act::ToggleDraft));
    }
    let method = MergeState::new(v.pr.clone(), Some(d)).selected(Some(d))?;
    let ok = matches!(
        d.merge_state_status.as_str(),
        "CLEAN" | "HAS_HOOKS" | "UNSTABLE" | ""
    );
    let style = if ok {
        t.glass_green_pill()
    } else {
        t.glass_amber_pill()
    };
    let more = click(
        row()
            .h_full()
            .w(28)
            .items_center()
            .justify_center()
            .child(symbol("chevron.down").size(8).weight(700).color(style.fg)),
        Act::MergeMenu,
    )
    .label("Merge method");
    let main = click(
        row()
            .h_full()
            .pl(14)
            .pr(8)
            .items_center()
            .child(text(method.label).size(12).color(style.fg).lines(1)),
        Act::Merge,
    );
    let n = row()
        .key("merge-pill")
        .h(30)
        .rounded(9.5)
        .clip()
        .border(1.0, style.border);
    Some(
        shade(fill(n, &style.fill), &style.shadow)
            .child(main)
            .child(more),
    )
}

fn header(app: &SupApp, win: f32) -> Node {
    let t = theme();
    let Some(v) = app.open() else { return stack() };
    let (pr, d) = (&v.pr, v.detail.as_deref());
    let title = d.map_or(pr.title.as_str(), |d| &d.title);
    let title = if title.is_empty() {
        format!("Pull request #{}", pr.number)
    } else {
        title.to_string()
    };
    let kind = crate::list::row_kind(app, pr);
    let (state, state_c) = match d.map(|d| d.state.as_str()) {
        Some("MERGED") => ("Merged", t.purple),
        Some("CLOSED") => ("Closed", t.red_bright),
        _ => (kind.label(), t.status_color(kind)),
    };
    let dot = || text("·").size(12).color(t.faint);
    let code = |s: &str, c: Color| {
        let act = Act::Copy(s.to_string(), "Copied branch name");
        click(
            text(s)
                .size(12)
                .font(crate::fonts::code())
                .color(c)
                .truncate()
                .max_w(360)
                .shrink(1.0)
                .min_w(0),
            act,
        )
        .hover(move |n| n.color(t.accent))
    };
    let head_ref = d.map_or(pr.head_ref_name.as_str(), |d| &d.head_ref_name);
    // The parsed patch is what the page shows, so its totals win once every file is in.
    let patch = app
        .patches
        .get(&pr.key())
        .filter(|f| d.is_some_and(|d| d.files.nodes.len().max(1) <= f.len()));
    let (adds, dels) = match patch {
        Some(f) => (
            f.iter().map(|f| f.additions as i64).sum(),
            f.iter().map(|f| f.deletions as i64).sum(),
        ),
        None => d.map_or((pr.additions, pr.deletions), |d| (d.additions, d.deletions)),
    };
    let author = d.map_or(pr.author_login(), |d| crate::model::login(&d.author));
    let mut meta = row().gap(8).items_center().h(18);
    meta = meta
        .child(text(state).size(12).weight(600).color(state_c).lines(1))
        .child(dot());
    meta = meta
        .child(text(author).size(12).color(t.text).lines(1))
        .child(dot());
    if !head_ref.is_empty() {
        meta = meta.child(code(head_ref, t.text_secondary));
        if let Some(d) = d {
            meta = meta
                .child(symbol("arrow.right").size(9).color(t.faint))
                .child(code(&d.base_ref_name, t.text_secondary));
        }
        meta = meta.child(dot());
    }
    meta = meta
        .child(
            text(format!("+{adds}"))
                .size(12)
                .color(t.green_bright)
                .lines(1),
        )
        .child(
            text(format!("−{dels}"))
                .size(12)
                .color(t.red_bright)
                .lines(1),
        );
    if v.loading {
        meta = meta.child(spinner(10.0, t.muted));
    }

    let counts = d.map(|d| {
        let (ok, bad, wait) = count_checks(d);
        let c = if bad > 0 {
            t.red_bright
        } else if wait > 0 {
            t.amber
        } else {
            t.green_bright
        };
        [
            (
                d.comments.nodes.len() + d.review_threads.nodes.len(),
                t.text_secondary,
            ),
            (
                d.changed_files.max(d.files.nodes.len() as i64) as usize,
                t.text_secondary,
            ),
            (d.all_commits.nodes.len(), t.text_secondary),
            (ok + bad + wait, c),
        ]
    });
    let mut tabs = row().gap(20).h(34);
    for (i, tab) in PrTab::ALL.into_iter().enumerate() {
        let on = tab == v.tab;
        let mut b = row()
            .key(format!("tab-{i}"))
            .h(34)
            .gap(6)
            .items_center()
            .child(
                text(tab.label())
                    .size(13)
                    .color(if on { t.text_bright } else { t.muted })
                    .lines(1)
                    .hover(move |n| n.color(t.text_bright)),
            );
        if let Some((n, c)) = counts.map(|c| c[i]) {
            b = b.child(
                row()
                    .h(18)
                    .min_w(18)
                    .px(6)
                    .rounded(9)
                    .items_center()
                    .justify_center()
                    .bg(t.badge_bg)
                    .child(text(n).size(11).color(c)),
            );
        }
        if on {
            b = b.child(
                stack()
                    .absolute()
                    .left(0)
                    .right(0)
                    .bottom(0)
                    .h(2)
                    .bg(t.accent),
            );
        }
        tabs = tabs.child(click(b, Act::Tab(tab)));
    }
    let mut line = row().w_full().items_center().justify_between().child(tabs);
    if let Some(s) = &v.search {
        line = line.child(search_box(s));
    }
    let copy = Act::Copy(title.clone(), "Copied PR title");
    let pad = ((win - MAX_W).max(0.0) / 2.0).round() + 24.0;
    col().w_full().shrink(0.0).border_b(1.0, t.border).child(
        col()
            .w_full()
            .px(pad)
            .child(
                col()
                    .pt(13)
                    .pb(9)
                    .gap(5)
                    .child(
                        row()
                            .gap(8)
                            .items_center()
                            .child(
                                click(
                                    text(&title)
                                        .size(18)
                                        .weight(700)
                                        .color(t.text_bright)
                                        .truncate()
                                        .shrink(1.0)
                                        .min_w(0),
                                    copy,
                                )
                                .tooltip("Copy title"),
                            )
                            .child(
                                text(format!("#{}", pr.number))
                                    .size(21)
                                    .weight(400)
                                    .color(t.muted)
                                    .lines(1),
                            ),
                    )
                    .child(meta),
            )
            .child(line),
    )
}

fn search_box(s: &crate::app::Search) -> Node {
    let t = theme();
    let found = match (s.text.is_empty(), s.hits.len()) {
        (true, _) => String::new(),
        (_, 0) => "None".into(),
        (_, n) => format!("{}/{n}", s.at + 1),
    };
    row()
        .w(240)
        .h(26)
        .mb(6)
        .px(9)
        .gap(6)
        .rounded(8)
        .items_center()
        .bg(t.control_bg())
        .border(1.0, t.border)
        .child(symbol("magnifyingglass").size(10).color(t.muted))
        .child(
            input(&s.text)
                .key("find")
                .grow()
                .size(12)
                .color(t.text_bright)
                .placeholder("Find in this tab")
                .on_change(|this: &mut SupApp, e, cx| this.find(e.text, cx)),
        )
        .child(text(found).size(11).color(t.muted).lines(1))
}

fn cards(app: &mut SupApp, tab: PrTab, win: f32) -> Node {
    let Some(d) = app.open().and_then(|v| v.detail.clone()) else {
        return col()
            .w_full()
            .grow()
            .items_center()
            .justify_center()
            .child(spinner(16.0, theme().muted));
    };
    let w = (win.min(MAX_W) - 48.0).min(920.0);
    let x = ((win - MAX_W).max(0.0) / 2.0).round() + 24.0;
    let key = format!(
        "{tab:?}|{:p}|{win}|{}|{}",
        std::sync::Arc::as_ptr(&d),
        app.look_key(),
        app.approving.len()
    );
    if app.tab_rows.key != key {
        let mut pieces = if tab == PrTab::Commits {
            commits(&d, w)
        } else {
            checks(app, &d, w)
        };
        pieces.iter_mut().for_each(|p| p.shift(x, 0.0));
        app.tab_rows = crate::app::Laid { key, pieces };
        app.refind();
    }
    rows(
        "rows",
        app.tab_rows.pieces.len(),
        win,
        |this, i| this.tab_rows.pieces.get(i).map_or(1.0, |p| p.h),
        |this, i| {
            let Some(p) = this.tab_rows.pieces.get(i) else {
                return stack();
            };
            crate::piece::draw_marked(this, p, crate::piece::Mark::of(this, i).as_ref())
        },
    )
    .w_full()
    .grow()
}

fn commits(d: &PrDetail, w: f32) -> Vec<Piece> {
    let t = theme();
    let day = |c: &crate::model::PrCommit| {
        c.commit
            .committed_date
            .map(|t| t.with_timezone(&chrono::Local).date_naive())
    };
    let mut out = vec![Piece::space(20.0)];
    for group in d.all_commits.nodes.chunk_by(|a, b| day(a) == day(b)) {
        let when = day(&group[0]).map_or("an unknown day".to_string(), |d| {
            d.format("%b %-d, %Y").to_string()
        });
        let mut head = Piece::space(27.0);
        head.line(
            4.0,
            0.0,
            19.0,
            w,
            &[
                span(format!("Commits on {when}"), ui(12.0, t.muted)),
                span(format!("  · {}", group.len()), ui(11.0, t.faint)),
            ],
        );
        out.push(head);
        let mut inner = Vec::new();
        for (i, c) in group.iter().enumerate() {
            let mut p = Piece::space(if i > 0 { 70.0 } else { 69.0 });
            let y = if i > 0 { 1.0 } else { 0.0 };
            if i > 0 {
                p.rect(16.0, 0.0, w - 32.0, 1.0, t.divider);
            }
            p.line(
                16.0,
                y + 12.0,
                22.0,
                w - 130.0,
                &[span(
                    c.commit.message_headline.clone(),
                    ui(13.5, t.text_bright),
                )],
            );
            let end = p.line(
                16.0,
                y + 38.0,
                19.0,
                w - 130.0,
                &[
                    span(c.author_name(), ui(12.0, t.text_secondary)),
                    span("  ·  ", ui(12.0, t.faint)),
                    span(
                        format!("committed {}", rel_time(c.commit.committed_date)),
                        ui(12.0, t.muted),
                    ),
                ],
            );
            if let Some(r) = &c.commit.status_check_rollup {
                p.round(
                    end + 8.0,
                    y + 44.0,
                    7.0,
                    7.0,
                    3.5,
                    state_color(&r.state),
                    None,
                );
            }
            let sha = c.commit.abbreviated_oid.clone();
            let bw = 20.0 + sha.len() as f32 * 7.0;
            p.button(
                w - 16.0 - bw,
                y + 22.0,
                bw,
                24.0,
                &sha,
                Look::Outline,
                Act::Copy(sha.clone(), "Copied commit SHA"),
            );
            inner.push(p);
        }
        out.extend(card(
            inner, w, 0.0, 0.0, 0.0, t.surface, t.border, 14.0, None,
        ));
        out.push(Piece::space(20.0));
    }
    out
}

fn state_color(result: &str) -> Color {
    let t = theme();
    match check_state(result) {
        1 => t.green_bright,
        -1 => t.red_bright,
        _ => t.amber,
    }
}

fn check_label(result: &str) -> String {
    match result {
        "SUCCESS" => "Successful",
        "SKIPPED" => "Skipped",
        "NEUTRAL" => "Neutral",
        "FAILURE" | "ERROR" => "Failing",
        "CANCELLED" => "Cancelled",
        "TIMED_OUT" => "Timed out",
        "IN_PROGRESS" => "In progress",
        "QUEUED" | "PENDING" | "EXPECTED" | "WAITING" | "REQUESTED" => "Queued",
        other => return other.to_lowercase().replace('_', " "),
    }
    .into()
}

fn checks(app: &SupApp, d: &PrDetail, w: f32) -> Vec<Piece> {
    let t = theme();
    let (ok, bad, wait) = count_checks(d);
    let mut out = vec![Piece::space(20.0)];
    let mut head = Piece::space(47.0);
    let (title, c) = match (ok + bad + wait, bad, wait) {
        (0, ..) => ("No checks on this pull request", t.muted),
        (_, 1.., _) => ("Some checks were not successful", t.red_bright),
        (_, _, 1..) => ("Some checks haven't completed yet", t.amber),
        _ => ("All checks have passed", t.green_bright),
    };
    head.round(16.0, 19.0, 8.0, 8.0, 4.0, c, None);
    head.line(
        34.0,
        12.0,
        22.0,
        w - 240.0,
        &[span(title, ui(13.5, t.text_bright).weight(600))],
    );
    let parts = [(bad, "failing"), (wait, "pending"), (ok, "successful")];
    let parts: Vec<_> = parts
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, s)| format!("{n} {s}"))
        .collect();
    head.line_end(
        w - 16.0,
        13.0,
        19.0,
        &[span(parts.join(", "), ui(12.0, t.muted))],
    );
    head.rect(1.0, 46.0, w - 2.0, 1.0, t.divider);
    let mut inner = vec![head];
    let mut list: Vec<_> = d
        .checks()
        .iter()
        .map(|c| (c.display_name(), c.result()))
        .collect();
    list.sort_by_key(|(_, r)| match check_state(r) {
        -1 => 0,
        0 => 1,
        _ => 2,
    });
    let runs = d.runs_awaiting_approval().len();
    if runs > 0 {
        let mut p = Piece::space(48.0);
        p.round(16.0, 20.5, 7.0, 7.0, 3.5, t.amber, None);
        p.line(
            33.0,
            14.0,
            20.0,
            w - 280.0,
            &[span(
                format!("{} awaiting approval", plural(runs, "workflow")),
                ui(13.0, t.text),
            )],
        );
        let busy = app
            .open()
            .is_some_and(|v| app.approving.contains(&v.pr.key()));
        let (label, look) = if busy {
            ("Approving…", Look::Off)
        } else {
            ("Approve workflows to run", Look::Outline)
        };
        p.button(
            w - 16.0 - 184.0,
            10.0,
            184.0,
            28.0,
            label,
            look,
            Act::ApproveRuns,
        );
        inner.push(p);
    }
    for (name, result) in list {
        let y = if inner.len() > 1 { 1.0 } else { 0.0 };
        let mut p = Piece::space(41.0 + y);
        if y > 0.0 {
            p.rect(16.0, 0.0, w - 32.0, 1.0, t.divider);
        }
        let c = state_color(&result);
        p.round(16.0, y + 17.0, 7.0, 7.0, 3.5, c, None);
        p.line(
            33.0,
            y + 10.0,
            21.0,
            w - 180.0,
            &[span(name, ui(13.0, t.text))],
        );
        p.line_end(
            w - 16.0,
            y + 11.0,
            19.0,
            &[span(check_label(&result), ui(12.0, c))],
        );
        inner.push(p);
    }
    out.extend(card(
        inner, w, 0.0, 0.0, 0.0, t.surface, t.border, 14.0, None,
    ));
    out.push(Piece::space(20.0));
    out
}

fn pr_footer(app: &SupApp, tab: PrTab) -> Node {
    let has_images = app.open().and_then(|v| v.detail.as_ref()).is_some_and(|d| {
        let jobs = crate::html::doc(&d.body, &d.body_html).images(theme().is_dark);
        jobs.iter()
            .any(|j| !crate::images::is_inline_badge_image(&j.alt, &j.key))
    });
    let hint = |l: &str, k: &str, a: Act| hint(l, k, Some(a)).px(0);
    let mut right = row().gap(14).items_center();
    if tab == PrTab::Files {
        right = right
            .child(hint("Layout", "s", Act::CycleLayout))
            .child(hint("Thread", "n", Act::StepThread(1)));
    } else if has_images {
        right = right.child(hint("Images", "i", Act::Gallery));
    }
    right = right
        .child(hint("Commands", "⌘K", Act::Palette))
        .child(hint("Back", "Esc", Act::ClosePr));
    footer(status_line(app).unwrap_or_else(row), right)
}

pub fn gallery(app: &SupApp, size: Size) -> Option<Node> {
    let t = theme();
    let g = app.open()?.gallery.as_ref()?;
    let (key, alt) = g.images.get(g.index)?;
    let max = (size.w - 160.0, size.h - 190.0);
    let pic = match app.images.get(key) {
        Some(ImageState::Ready(p)) => {
            let k = (max.0 / p.w).min(max.1 / p.h).min(2.0);
            image(&p.pixels)
                .contain()
                .w((p.w * k).round())
                .h((p.h * k).round())
        }
        Some(ImageState::Failed(e)) => row()
            .w(420)
            .h(200)
            .items_center()
            .justify_center()
            .child(text(e).size(13).color(t.red_bright)),
        _ => row()
            .w(420)
            .h(200)
            .items_center()
            .justify_center()
            .child(spinner(18.0, t.muted)),
    };
    let n = g.images.len();
    let count = if n > 1 {
        format!("{} / {n}", g.index + 1)
    } else {
        String::new()
    };
    let head = row()
        .w_full()
        .justify_between()
        .gap(16)
        .child(
            text(if alt.is_empty() { "Image Preview" } else { alt })
                .size(14)
                .weight(600)
                .color(t.text_bright)
                .truncate()
                .shrink(1.0)
                .min_w(0),
        )
        .child(
            row()
                .gap(8)
                .child(text(count).size(12).color(t.muted))
                .child(text("Esc to close").size(12).color(t.muted)),
        );
    let arrow = |name: &str, by: isize| {
        click(
            row()
                .w(36)
                .h(36)
                .rounded(18)
                .items_center()
                .justify_center()
                .bg(t.modal_surface)
                .child(symbol(name).size(14).color(t.text)),
            Act::GalleryStep(by),
        )
        .hover(move |n| n.bg(t.surface_hover))
    };
    let body = shade(
        col()
            .p(16)
            .gap(12)
            .rounded(20)
            .opaque()
            .bg(t.modal_surface)
            .border(1.0, t.border_strong)
            .child(head)
            .child(pic),
        &t.modal_shadow(),
    );
    let mut line = row().gap(16).items_center();
    if n > 1 {
        line = line
            .child(arrow("chevron.left", -1))
            .child(body)
            .child(arrow("chevron.right", 1));
    } else {
        line = line.child(body);
    }
    Some(
        col()
            .absolute()
            .inset(0)
            .items_center()
            .justify_center()
            .bg(t.modal_backdrop())
            .opaque()
            .on_click(|this: &mut SupApp, _, cx| this.run(Act::CloseGallery, cx))
            .child(line),
    )
}
