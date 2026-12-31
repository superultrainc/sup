//! The Conversation tab and the preview pane: markdown, cards and the merge box, laid out as pieces.

use std::sync::Arc;

use coffee::*;

use crate::app::{Act, Laid, PrTab, SupApp, theme};
use crate::images::{ImageState, is_inline_badge_image};
use crate::markdown::{
    InlineSpan, MdBlock, MdTable, TableAlign, parse_inline_cached, parse_markdown_cached,
};
use crate::model::{
    PR, PrCommit, PrDetail, ReviewThread, Time, get_requested_reviewer_names, login,
};
use crate::piece::{Look, Mark, Piece, Prim, mono, paragraph, rows, span, ui};
use crate::richtext::{Span, Style, advance, wrap};
use crate::theme::{mix, with_alpha};
use crate::widgets::*;

const GAP: f32 = 10.0;

pub fn rel_time(t: Option<Time>) -> String {
    let Some(t) = t else { return String::new() };
    let d = chrono::Utc::now().signed_duration_since(t);
    match (d.num_minutes(), d.num_hours(), d.num_days()) {
        (..=0, ..) => "just now".into(),
        (m @ 1..=59, ..) => format!("{m}m ago"),
        (_, h @ ..=23, _) => format!("{h}h ago"),
        (_, _, d @ ..=29) => format!("{d}d ago"),
        _ => t
            .with_timezone(&chrono::Local)
            .format("%b %-d, %Y")
            .to_string(),
    }
}

pub fn plural(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

// ---- Markdown ----

pub fn inline(text: &str, base: Style) -> Vec<Span> {
    let t = theme();
    let link = |url: &str| Some(Act::Url(url.to_string()));
    let code = Style {
        bg: Some(t.chip_bg),
        color: t.text_bright,
        ..base
    };
    let mut out = Vec::new();
    for s in parse_inline_cached(text).iter() {
        out.push(match s {
            InlineSpan::Text(s) => span(s.clone(), base),
            InlineSpan::Code(s) => span(format!("\u{200a}{s}\u{200a}"), code),
            InlineSpan::Bold(s) => span(
                s.clone(),
                Style {
                    color: t.text_bright,
                    ..base.weight(600)
                },
            ),
            InlineSpan::BoldCode(s) => span(format!("\u{200a}{s}\u{200a}"), code.weight(600)),
            InlineSpan::Italic(s) => span(
                s.clone(),
                Style {
                    italic: true,
                    ..base
                },
            ),
            InlineSpan::Link { label, url } => Span {
                text: label.clone(),
                style: Style {
                    color: t.accent,
                    ..base
                },
                link: link(url),
            },
            InlineSpan::Image { .. } => continue,
        });
    }
    out
}

fn picture_size(app: &SupApp, url: &str, alt: &str, width: Option<u32>, max: f32) -> (f32, f32) {
    let badge = is_inline_badge_image(alt, url);
    let Some(ImageState::Ready(p)) = app.images.get(url) else {
        return if badge {
            (90.0, 20.0)
        } else {
            (360f32.min(max), 120.0)
        };
    };
    let (max_w, max_h) = match (badge || p.h <= 36.0, width) {
        (true, _) => (max, 20.0),
        (_, Some(w)) => (max.min(w as f32).min(560.0), 300.0),
        _ => (max.min(560.0), 300.0),
    };
    let k = (max_w / p.w).min(max_h / p.h).min(1.0);
    ((p.w * k).round().max(1.0), (p.h * k).round().max(1.0))
}

/// Text with the pictures inside it on rows of their own after it.
fn flow(app: &SupApp, text: &str, base: Style, x: f32, w: f32, line: f32) -> Vec<Piece> {
    let spans = inline(text, base);
    let mut out = match spans.iter().any(|s| !s.text.trim().is_empty()) {
        true => paragraph(&spans, x, w, line),
        false => Vec::new(),
    };
    let mut at = Piece::default();
    let mut right = 0.0;
    for s in parse_inline_cached(text).iter() {
        let InlineSpan::Image { url, alt, width } = s else {
            continue;
        };
        let (iw, ih) = picture_size(app, url, alt, *width, w);
        if right > 0.0 && right + iw > w {
            out.push(std::mem::take(&mut at));
            right = 0.0;
        }
        at.prims.push(Prim::Image {
            key: url.clone(),
            x: x + right,
            y: 2.0,
            w: iw,
            h: ih,
        });
        at.h = at.h.max(ih + 4.0);
        right += iw + 6.0;
    }
    if !at.prims.is_empty() {
        out.push(at);
    }
    out
}

pub fn markdown(app: &SupApp, blocks: &[MdBlock], w: f32) -> Vec<Piece> {
    let t = theme();
    let prose = ui(14.0, t.text);
    let mut out: Vec<Piece> = Vec::new();
    for b in blocks {
        if !out.is_empty() {
            out.push(Piece::space(GAP));
        }
        match b {
            MdBlock::Heading { level, text } => {
                let (size, line, top) = match level {
                    1 => (17.0, 23.0, 4.0),
                    2 => (15.0, 21.0, 4.0),
                    3 => (13.5, 19.5, 2.0),
                    _ => (13.0, 19.0, 2.0),
                };
                out.push(Piece::space(top));
                out.extend(flow(
                    app,
                    text,
                    ui(size, t.text_bright).weight(700),
                    0.0,
                    w,
                    line,
                ));
            }
            MdBlock::Paragraph(s) => out.extend(flow(app, s, prose, 0.0, w, 21.5)),
            MdBlock::Bullet { text, checked } => {
                let mut lines = flow(app, text, prose, 19.0, w - 19.0, 21.5);
                if let Some(p) = lines.first_mut() {
                    match checked {
                        None => p.rect(4.0, 8.0, 5.0, 5.0, t.muted),
                        Some(on) => {
                            let c = if *on { t.accent } else { t.border_strong };
                            p.icon(
                                if *on {
                                    "checkmark.square.fill"
                                } else {
                                    "square"
                                },
                                0.0,
                                4.0,
                                12.0,
                                c,
                            );
                        }
                    }
                }
                out.extend(lines);
            }
            MdBlock::Numbered { marker, text } => {
                let m = ui(13.0, t.muted);
                let left = (advance(marker, &m) + 8.0).max(20.0);
                let mut lines = flow(app, text, prose, left, w - left, 21.5);
                if let Some(p) = lines.first_mut() {
                    p.line(0.0, 0.0, 21.5, left, &[span(marker.clone(), m)]);
                }
                out.extend(lines);
            }
            MdBlock::Quote(s) => {
                let lines = flow(app, s, ui(13.0, t.muted), 14.0, w - 14.0, 20.0);
                out.extend(lines.into_iter().map(|mut p| {
                    p.rect(0.0, 0.0, 2.0, p.h, t.border_strong);
                    p
                }));
            }
            MdBlock::CodeBlock { lang, code } => {
                let style = mono(12.0, t.text);
                let mut lines = Vec::new();
                if !lang.is_empty() {
                    let mut p = Piece::space(24.0);
                    p.line(
                        12.0,
                        4.0,
                        16.0,
                        w - 24.0,
                        &[span(lang.clone(), mono(10.5, t.faint))],
                    );
                    lines.push(p);
                }
                for l in code.trim_end_matches('\n').split('\n') {
                    let l = [span(l.replace('\t', "    "), style)];
                    for runs in code_wrap(&l, w - 24.0) {
                        let mut p = Piece::space(18.0);
                        for run in runs {
                            p.prims.push(Prim::Text {
                                x: 12.0 + run.x,
                                y: 0.0,
                                line: 18.0,
                                run,
                            });
                        }
                        lines.push(p);
                    }
                }
                out.extend(card(lines, w, 0.0, 8.0, 8.0, t.bg, t.border, 6.0, None));
            }
            MdBlock::Table(tb) => out.extend(table(tb, w)),
            MdBlock::Image { url, alt, width } => {
                let (iw, ih) = picture_size(app, url, alt, *width, w);
                let mut p = Piece::space(ih);
                p.prims.push(Prim::Image {
                    key: url.clone(),
                    x: 0.0,
                    y: 0.0,
                    w: iw,
                    h: ih,
                });
                if ih > 60.0 && iw > 120.0 {
                    p.round(
                        iw - 93.0,
                        4.0,
                        89.0,
                        21.0,
                        5.0,
                        with_alpha(t.bg, 0.85),
                        None,
                    );
                    p.icon(
                        "arrow.up.left.and.arrow.down.right",
                        iw - 86.0,
                        10.0,
                        8.0,
                        t.text_secondary,
                    );
                    p.line(
                        iw - 71.0,
                        4.5,
                        20.0,
                        60.0,
                        &[span("Expand", ui(11.0, t.text_secondary))],
                    );
                    p.round(
                        iw - 27.0,
                        6.0,
                        17.0,
                        17.0,
                        5.0,
                        t.keycap_fill(),
                        Some(t.keycap_border()),
                    );
                    p.line(iw - 20.0, 4.5, 20.0, 10.0, &[span("i", ui(10.0, t.muted))]);
                }
                out.push(p);
            }
            MdBlock::Rule => {
                let mut p = Piece::space(9.0);
                p.rect(0.0, 4.0, w, 1.0, t.border);
                out.push(p);
            }
        }
    }
    out
}

/// Wrapping for code: like prose, but the indent is kept.
fn code_wrap(spans: &[Span], w: f32) -> Vec<Vec<crate::richtext::Run>> {
    let text = &spans[0].text;
    let indent = &text[..text.len() - text.trim_start().len()];
    if indent.is_empty() {
        return wrap(spans, w);
    }
    let left = advance(indent, &spans[0].style).min(w * 0.5);
    let mut lines = wrap(&[span(text.trim_start(), spans[0].style)], w - left);
    lines.iter_mut().flatten().for_each(|r| r.x += left);
    lines
}

fn table(tb: &MdTable, w: f32) -> Vec<Piece> {
    let t = theme();
    let n = tb.headers.len().max(1);
    let head = ui(13.0, t.text_bright).weight(600);
    let body = ui(13.0, t.text);
    let cell = |s: Option<&String>, st: Style| inline(s.map_or("", String::as_str), st);
    let natural =
        |spans: &[Span]| -> f32 { spans.iter().map(|s| advance(&s.text, &s.style)).sum() };
    let mut want = vec![40.0f32; n];
    for (c, want) in want.iter_mut().enumerate() {
        *want = want.max(natural(&cell(tb.headers.get(c), head)));
        for r in &tb.rows {
            *want = want.max(natural(&cell(r.get(c), body)));
        }
    }
    // Narrow columns keep their width; the wide ones share what is left.
    let room = w - n as f32 * 24.0 - 2.0;
    let mut widths = want.clone();
    let (mut left, mut open) = (room, (0..n).collect::<Vec<_>>());
    while !open.is_empty() {
        let share = left / open.len() as f32;
        let small: Vec<usize> = open.iter().copied().filter(|&c| want[c] <= share).collect();
        if small.is_empty() {
            open.iter().for_each(|&c| widths[c] = share.max(40.0));
            break;
        }
        left -= small.iter().map(|&c| want[c]).sum::<f32>();
        open.retain(|c| !small.contains(c));
    }
    let total: f32 = widths.iter().map(|w| w + 24.0).sum();
    let row = |cells: &dyn Fn(usize) -> Vec<Span>, bg: Option<Color>| {
        let mut p = Piece::default();
        let mut x = 0.0;
        for (c, &cw) in widths.iter().enumerate() {
            let mut inner = Piece::joined(paragraph(&cells(c), 0.0, cw, 19.0));
            let used = inner.prims.iter().fold(0.0f32, |m, p| match p {
                Prim::Text { x, run, .. } => m.max(x + run.w),
                _ => m,
            });
            let dx = match tb.alignments.get(c) {
                Some(TableAlign::Right) => cw - used,
                Some(TableAlign::Center) => (cw - used) / 2.0,
                _ => 0.0,
            };
            inner.shift(x + 12.0 + dx, 7.0);
            p.h = p.h.max(inner.h + 14.0);
            p.prims.append(&mut inner.prims);
            x += cw + 24.0;
        }
        if let Some(bg) = bg {
            p.prims.insert(
                0,
                Prim::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: total,
                    h: p.h,
                    color: bg,
                    radius: [0.0; 4],
                    border: None,
                },
            );
        }
        p.rect(0.0, p.h - 1.0, total, 1.0, t.divider);
        p
    };
    let mut out = vec![row(&|c| cell(tb.headers.get(c), head), Some(t.surface_alt))];
    out.extend(tb.rows.iter().map(|r| row(&|c| cell(r.get(c), body), None)));
    out
}

// ---- Cards ----

/// Draws one box behind a run of pieces, so a long card still virtualizes line by line.
pub fn card(
    mut inner: Vec<Piece>,
    w: f32,
    pad_x: f32,
    top: f32,
    bottom: f32,
    bg: Color,
    border: Color,
    r: f32,
    bar: Option<Color>,
) -> Vec<Piece> {
    inner.iter_mut().for_each(|p| p.shift(pad_x, 0.0));
    let mut all = vec![Piece::space(top.max(r))];
    if top < r && !inner.is_empty() {
        // Not enough padding to hold the corner: the first line goes in the corner's slice.
        let mut first = inner.remove(0);
        first.shift(0.0, top);
        all[0].h = (first.h + top).max(r);
        all[0].prims = first.prims;
    }
    all.append(&mut inner);
    // Likewise at the bottom, unless the last line is too short to hold the corner.
    match all.last_mut() {
        Some(p) if bottom < r && p.h + bottom >= r => p.h += bottom,
        _ => all.push(Piece::space(bottom.max(r))),
    }
    let last = all.len() - 1;
    for (i, p) in all.iter_mut().enumerate() {
        let (tr, br) = (
            if i == 0 { r } else { 0.0 },
            if i == last { r } else { 0.0 },
        );
        let (y0, y1) = (
            if i == 0 { 1.0 } else { 0.0 },
            if i == last { 1.0 } else { 0.0 },
        );
        let inset = |r: f32| (r - 1.0).max(0.0);
        let mut chrome = vec![
            Prim::Rect {
                x: 0.0,
                y: 0.0,
                w,
                h: p.h,
                color: border,
                radius: [tr, tr, br, br],
                border: None,
            },
            Prim::Rect {
                x: 1.0,
                y: y0,
                w: w - 2.0,
                h: p.h - y0 - y1,
                color: bg,
                radius: [inset(tr), inset(tr), inset(br), inset(br)],
                border: None,
            },
        ];
        if let Some(c) = bar {
            chrome.push(Prim::Rect {
                x: 0.0,
                y: 0.0,
                w: 3.0,
                h: p.h,
                color: c,
                radius: [tr, 0.0, 0.0, br],
                border: None,
            });
        }
        p.prims.splice(0..0, chrome);
    }
    all
}

fn connector() -> Piece {
    let mut p = Piece::space(12.0);
    p.rect(16.0, 0.0, 1.0, 12.0, theme().border);
    p
}

fn byline(who: &str, what: &str, at: Option<Time>, w: f32, is_author: bool) -> Piece {
    let t = theme();
    let mut p = Piece::space(20.0);
    let said = format!("{what} {}", rel_time(at));
    p.line(
        0.0,
        0.0,
        20.0,
        w - 60.0,
        &[
            span(who, ui(13.0, t.text_bright).weight(600)),
            span("  ·  ", ui(12.0, t.faint)),
            span(said.trim(), ui(12.0, t.muted)),
        ],
    );
    if is_author {
        p.line_end(w, 0.0, 20.0, &[span("Author", ui(11.0, t.faint))]);
    }
    p
}

fn review_item(
    app: &SupApp,
    who: &str,
    state: &str,
    body: &str,
    at: Option<Time>,
    w: f32,
) -> Vec<Piece> {
    let t = theme();
    let (color, verb) = match state {
        "APPROVED" => (t.green_bright, "approved these changes"),
        "CHANGES_REQUESTED" => (t.red_bright, "requested changes"),
        "DISMISSED" => (t.muted, "had a review dismissed"),
        _ => (t.muted, "reviewed"),
    };
    let line = [
        span(who, ui(13.0, t.text_bright).weight(600)),
        span(format!(" {verb}"), ui(13.0, color)),
        span(format!("  ·  {}", rel_time(at)), ui(12.0, t.muted)),
    ];
    let md = parse_markdown_cached(body);
    if md.blocks.is_empty() {
        let mut p = Piece::space(24.0);
        p.round(12.0, 8.0, 9.0, 9.0, 4.5, color, None);
        p.line(32.0, 2.0, 20.0, w - 32.0, &line);
        return vec![p];
    }
    let mut head = Piece::space(34.0);
    head.rect(-16.0 + 3.0, -1.0, w - 4.0, 34.0, t.surface_alt);
    head.line(0.0, 6.0, 20.0, w - 32.0, &line);
    let mut inner = vec![head, Piece::space(10.0)];
    inner.extend(markdown(app, &md.blocks, w - 32.0));
    card(
        inner,
        w,
        16.0,
        1.0,
        12.0,
        t.surface,
        t.divider,
        12.0,
        Some(color),
    )
}

pub fn thread_loc(t: &ReviewThread) -> String {
    match (t.line.or(t.original_line), t.start_line) {
        (Some(b), Some(a)) if a != b => format!("{}:{a}-{b}", t.path),
        (Some(b), _) => format!("{}:{b}", t.path),
        _ => t.path.clone(),
    }
}

fn thread_item(app: &SupApp, th: &ReviewThread, w: f32) -> Vec<Piece> {
    let t = theme();
    let loc = thread_loc(th);
    if th.is_resolved {
        let mut p = Piece::space(24.0);
        p.icon("checkmark.circle", 11.0, 6.0, 11.0, t.muted);
        let n = th.comments.nodes.len();
        p.line(
            32.0,
            2.0,
            20.0,
            w - 32.0,
            &[
                span("Resolved conversation on ", ui(12.0, t.muted)),
                span(loc, mono(11.5, t.text_secondary)),
                span(format!("  ·  {}", plural(n, "comment")), ui(12.0, t.faint)),
            ],
        );
        return vec![p];
    }
    let mut head = Piece::space(32.0);
    head.rect(-15.0, 31.0, w - 2.0, 1.0, t.divider);
    let to_files = Some(Act::Tab(PrTab::Files));
    let style = mono(12.0, t.text_secondary);
    head.line(
        0.0,
        6.0,
        20.0,
        w - 120.0,
        &[Span {
            text: loc,
            style,
            link: to_files,
        }],
    );
    if th.is_outdated {
        head.round(w - 32.0 - 62.0, 7.0, 62.0, 18.0, 4.0, t.chip_bg, None);
        head.line_end(w - 40.0, 7.0, 18.0, &[span("Outdated", ui(10.5, t.muted))]);
    }
    let mut inner = vec![head];
    let hunk = th
        .comments
        .nodes
        .first()
        .map_or("", |c| c.diff_hunk.as_str());
    let hunk: Vec<&str> = hunk.lines().filter(|l| !l.starts_with("@@")).collect();
    for l in &hunk[hunk.len().saturating_sub(3)..] {
        let (bg, fg) = match l.as_bytes().first() {
            Some(b'+') => (t.add_bg, t.add_num),
            Some(b'-') => (t.del_bg, t.del_num),
            _ => (t.bg, t.text_secondary),
        };
        let mut p = Piece::space(19.0);
        p.rect(-15.0, 0.0, w - 2.0, 19.0, bg);
        p.line(
            0.0,
            0.0,
            19.0,
            w - 32.0,
            &[span(l.replace('\t', "    "), mono(11.5, fg))],
        );
        inner.push(p);
    }
    for (i, c) in th.comments.nodes.iter().enumerate() {
        let mut top = Piece::space(10.0);
        if i > 0 {
            inner.push(Piece::space(10.0));
            top.rect(-15.0, 0.0, w - 2.0, 1.0, t.divider);
        }
        inner.push(top);
        inner.push(byline(login(&c.author), "", c.created_at, w - 32.0, false));
        inner.push(Piece::space(4.0));
        inner.extend(markdown(
            app,
            &parse_markdown_cached(&c.body).blocks,
            w - 32.0,
        ));
    }
    card(inner, w, 16.0, 1.0, 12.0, t.surface, t.divider, 12.0, None)
}

fn commit_group(commits: &[&PrCommit], w: f32) -> Piece {
    let t = theme();
    let mut p = Piece::default();
    let n = commits.len();
    let first = commits[0];
    p.round(12.5, 10.0, 8.0, 8.0, 4.0, t.muted, None);
    p.round(13.5, 11.0, 6.0, 6.0, 3.0, t.bg, None);
    p.line(
        32.0,
        4.0,
        20.0,
        w - 32.0,
        &[
            span(first.author_name(), ui(12.0, t.text).weight(600)),
            span(
                format!(
                    "  added {} · {}",
                    plural(n, "commit"),
                    rel_time(first.commit.committed_date)
                ),
                ui(12.0, t.muted),
            ),
        ],
    );
    p.h = 28.0;
    for c in commits.iter().take(5) {
        let sha = mono(11.0, t.muted);
        let sw = advance(&c.commit.abbreviated_oid, &sha) + 12.0;
        p.round(32.0, p.h + 1.0, sw, 18.0, 4.0, t.chip_bg, None);
        p.line(
            38.0,
            p.h,
            20.0,
            sw,
            &[span(c.commit.abbreviated_oid.clone(), sha)],
        );
        let title = span(
            c.commit.message_headline.clone(),
            ui(12.0, t.text_secondary),
        );
        p.line(32.0 + sw + 10.0, p.h, 20.0, w - 52.0 - sw, &[title]);
        p.h += 24.0;
    }
    if n > 5 {
        p.line(
            32.0,
            p.h,
            20.0,
            w,
            &[span(
                format!("… {} more in Commits", n - 5),
                ui(12.0, t.faint),
            )],
        );
        p.h += 22.0;
    }
    p.h += 2.0;
    p.prims.insert(
        0,
        Prim::Rect {
            x: 16.0,
            y: 0.0,
            w: 1.0,
            h: p.h,
            color: t.border,
            radius: [0.0; 4],
            border: None,
        },
    );
    p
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

/// Passed, failed and pending, with runs held for approval counted as pending.
pub fn count_checks(d: &PrDetail) -> (usize, usize, usize) {
    let of = |want: i8| {
        d.checks()
            .iter()
            .filter(|c| check_state(&c.result()) == want)
            .count()
    };
    (of(1), of(-1), of(0) + d.runs_awaiting_approval().len())
}

/// Each reviewer's standing verdict, in the order they first reviewed.
pub fn latest_reviews(d: &PrDetail) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for r in &d.reviews.nodes {
        let who = login(&r.author);
        if who.is_empty() || who == login(&d.author) || r.state == "PENDING" {
            continue;
        }
        match out.iter_mut().find(|(n, _)| n == who) {
            // A later comment doesn't undo a verdict.
            Some((_, s)) if r.state != "COMMENTED" || s == "COMMENTED" => *s = r.state.clone(),
            Some(_) => {}
            None => out.push((who.to_string(), r.state.clone())),
        }
    }
    out
}

fn merge_box(app: &SupApp, d: &PrDetail, w: f32, approve: bool) -> Vec<Piece> {
    let t = theme();
    let mut rows: Vec<(i8, String, String)> = Vec::new();
    let mut add = |ok: i8, title: &str, sub: String| rows.push((ok, title.to_string(), sub));
    match d.state.as_str() {
        "MERGED" => add(
            2,
            "Pull request successfully merged and closed",
            String::new(),
        ),
        "CLOSED" => add(-1, "Closed with unmerged commits", String::new()),
        _ => {
            if d.is_draft {
                let sub = "Mark it ready to notify reviewers and allow merging";
                add(0, "This pull request is still a draft", sub.into());
            }
            let latest = latest_reviews(d);
            let by = |s: &str| -> Vec<&str> {
                latest
                    .iter()
                    .filter(|(_, v)| v == s)
                    .map(|(n, _)| n.as_str())
                    .collect()
            };
            let (yes, no) = (by("APPROVED"), by("CHANGES_REQUESTED"));
            let decision = d.review_decision.as_deref().unwrap_or("");
            if decision == "CHANGES_REQUESTED" || !no.is_empty() {
                let sub = format!(
                    "{} requesting changes by {}",
                    plural(no.len(), "review"),
                    no.join(", ")
                );
                add(-1, "Changes requested", sub);
            } else if decision == "APPROVED" || (decision.is_empty() && !yes.is_empty()) {
                let sub = format!(
                    "{} by {}",
                    plural(yes.len(), "approving review"),
                    yes.join(", ")
                );
                add(1, "Changes approved", sub);
            } else if decision == "REVIEW_REQUIRED" {
                add(
                    0,
                    "Review required",
                    "At least 1 approving review is required to merge".into(),
                );
            } else {
                add(0, "No reviews yet", String::new());
            }
            if !d.checks().is_empty() {
                let (ok, bad, wait) = count_checks(d);
                if bad > 0 {
                    let sub = format!("{bad} failing, {ok} successful, {wait} pending");
                    add(-1, "Some checks were not successful", sub);
                } else if wait > 0 {
                    add(
                        0,
                        "Some checks haven't completed yet",
                        format!("{wait} pending, {ok} successful"),
                    );
                } else {
                    add(1, "All checks have passed", plural(ok, "successful check"));
                }
            }
            match d.mergeable.as_str() {
                "MERGEABLE" => add(
                    1,
                    "This branch has no conflicts with the base branch",
                    String::new(),
                ),
                "CONFLICTING" => add(
                    -1,
                    "This branch has conflicts that must be resolved",
                    String::new(),
                ),
                _ => add(0, "Checking for ability to merge…", String::new()),
            }
        }
    }
    let color = |ok: i8| match ok {
        2 => t.purple,
        1 => t.green_bright,
        0 => t.amber,
        _ => t.red_bright,
    };
    let overall = rows.iter().map(|r| r.0).min().unwrap_or(0);
    let mut inner = Vec::new();
    let waiting = d.runs_awaiting_approval().len();
    if waiting > 0 {
        let mut p = Piece::space(52.0);
        p.round(2.0, 15.0, 7.0, 7.0, 3.5, t.amber, None);
        let title = format!("{} awaiting approval", plural(waiting, "workflow"));
        p.line(
            22.0,
            8.0,
            20.0,
            w - 240.0,
            &[span(title, ui(13.0, t.text_bright).weight(600))],
        );
        let sub = "This workflow needs a maintainer's approval to run";
        p.line(22.0, 27.0, 17.0, w - 240.0, &[span(sub, ui(12.0, t.muted))]);
        if approve {
            let busy = app
                .open()
                .is_some_and(|v| app.approving.contains(&v.pr.key()));
            let (label, look) = if busy {
                ("Approving…", Look::Off)
            } else {
                ("Approve workflows to run", Look::Outline)
            };
            p.button(
                w - 32.0 - 184.0,
                12.0,
                184.0,
                28.0,
                label,
                look,
                Act::ApproveRuns,
            );
        }
        inner.push(p);
    }
    for (ok, title, sub) in rows {
        let mut p = Piece::space(if sub.is_empty() { 34.0 } else { 50.0 });
        if !inner.is_empty() {
            p.rect(0.0, 0.0, w - 32.0, 1.0, t.divider);
        }
        p.round(2.0, 13.5, 7.0, 7.0, 3.5, color(ok), None);
        p.line(
            22.0,
            7.0,
            20.0,
            w - 60.0,
            &[span(title, ui(13.0, t.text_bright).weight(600))],
        );
        p.line(22.0, 26.0, 17.0, w - 60.0, &[span(sub, ui(12.0, t.muted))]);
        inner.push(p);
    }
    card(
        inner,
        w,
        16.0,
        4.0,
        4.0,
        t.surface,
        t.divider,
        12.0,
        Some(color(overall)),
    )
}

// ---- The page ----

enum Item<'a> {
    Comment(&'a crate::model::Comment),
    Review(&'a crate::model::Review),
    Thread(&'a ReviewThread),
    Commit(&'a PrCommit),
}

/// Reviewers and labels in one row, where there is no room for the sidebar.
fn people_row(pr: &PR, d: &PrDetail, w: f32) -> Vec<Piece> {
    let t = theme();
    let small = |c: Color| ui(12.0, c);
    let mut out = vec![Piece::space(24.0)];
    let mut x = 0.0;
    let done = latest_reviews(d);
    let state = |s: &str| match s {
        "APPROVED" => t.green_bright,
        "CHANGES_REQUESTED" => t.red_bright,
        _ => t.text_secondary,
    };
    let mut names: Vec<_> = done.iter().map(|(n, s)| (n.clone(), state(s))).collect();
    names.extend(
        requested(pr, d)
            .into_iter()
            .filter(|n| !done.iter().any(|(m, _)| m == n))
            .map(|n| (n, t.amber)),
    );
    if !names.is_empty() {
        let mut spans = vec![span("Reviewer  ·  ", small(t.faint))];
        for (i, (name, c)) in names.into_iter().enumerate() {
            if i > 0 {
                spans.push(span(", ", small(t.faint)));
            }
            spans.push(span(name, small(c)));
        }
        x = out[0].line(0.0, 0.0, 20.0, w, &spans) + 12.0;
    }
    for l in &d.labels.nodes {
        let (bg, fg) = crate::theme::label_colors(&l.color);
        let style = ui(11.0, fg).weight(600);
        let lw = (advance(&l.name, &style) + 20.0).min(w);
        if x > 0.0 && x + lw > w {
            out.push(Piece::space(24.0));
            x = 0.0;
        }
        let p = out.last_mut().unwrap();
        p.round(x, 0.0, lw, 20.0, 10.0, bg, None);
        p.line(
            x + 10.0,
            0.0,
            20.0,
            lw - 20.0 + 1.0,
            &[span(l.name.clone(), style)],
        );
        x += lw + 12.0;
    }
    if x == 0.0 {
        return Vec::new();
    }
    out.push(Piece::space(10.0));
    out
}

fn timeline(
    app: &SupApp,
    pr: &PR,
    d: &PrDetail,
    w: f32,
    compact: bool,
    approve: bool,
) -> Vec<Piece> {
    let t = theme();
    let author = login(&d.author);
    let mut out = vec![Piece::space(20.0)];
    if compact {
        out.extend(people_row(pr, d, w));
    }
    out.extend([
        byline(author, "opened", d.created_at, w, true),
        Piece::space(12.0),
    ]);
    let body = parse_markdown_cached(&d.body);
    if body.blocks.is_empty() {
        let none = Style {
            italic: true,
            ..ui(14.0, t.muted)
        };
        out.extend(paragraph(
            &[span("No description provided.", none)],
            0.0,
            w,
            21.5,
        ));
    }
    out.extend(markdown(app, &body.blocks, w));
    let mut rule = Piece::space(17.0);
    rule.rect(0.0, 16.0, w, 1.0, t.divider);
    out.push(rule);

    let mut items: Vec<(Option<Time>, Item)> = Vec::new();
    items.extend(
        d.comments
            .nodes
            .iter()
            .map(|c| (c.created_at, Item::Comment(c))),
    );
    for r in &d.reviews.nodes {
        let silent = r.state == "COMMENTED" && parse_markdown_cached(&r.body).blocks.is_empty();
        if r.state != "PENDING" && !silent {
            items.push((r.submitted_at, Item::Review(r)));
        }
    }
    for th in &d.review_threads.nodes {
        if let Some(first) = th.comments.nodes.first() {
            items.push((first.created_at, Item::Thread(th)));
        }
    }
    items.extend(
        d.all_commits
            .nodes
            .iter()
            .map(|c| (c.commit.committed_date, Item::Commit(c))),
    );
    items.sort_by_key(|(at, _)| *at);

    let mut i = 0;
    while i < items.len() {
        out.push(connector());
        match &items[i].1 {
            Item::Comment(c) => {
                let who = login(&c.author);
                let mut inner = vec![
                    byline(who, "commented", c.created_at, w - 32.0, who == author),
                    Piece::space(6.0),
                ];
                inner.extend(markdown(
                    app,
                    &parse_markdown_cached(&c.body).blocks,
                    w - 32.0,
                ));
                out.extend(card(
                    inner, w, 16.0, 12.0, 12.0, t.surface, t.divider, 12.0, None,
                ));
            }
            Item::Review(r) => out.extend(review_item(
                app,
                login(&r.author),
                &r.state,
                &r.body,
                r.submitted_at,
                w,
            )),
            Item::Thread(th) => out.extend(thread_item(app, th, w)),
            Item::Commit(_) => {
                let run = items[i..].iter().map_while(|(_, it)| match it {
                    Item::Commit(c) => Some(*c),
                    _ => None,
                });
                let run: Vec<_> = run.collect();
                i += run.len() - 1;
                out.push(commit_group(&run, w));
            }
        }
        i += 1;
    }
    out.push(connector());
    out.extend(merge_box(app, d, w, approve));
    out.push(Piece::space(40.0));
    out
}

fn relayout(
    app: &SupApp,
    laid: &mut Laid,
    pr: &PR,
    d: &Arc<PrDetail>,
    x: f32,
    w: f32,
    compact: bool,
    approve: bool,
) {
    let busy = app.approving.len();
    let key = format!(
        "{:p}|{x}|{w}|{compact}|{}|{}|{busy}",
        Arc::as_ptr(d),
        app.image_gen,
        app.look_key()
    );
    if laid.key != key {
        laid.pieces = timeline(app, pr, d, w, compact, approve);
        laid.pieces.iter_mut().for_each(|p| p.shift(x, 0.0));
        laid.key = key;
    }
}

fn waiting(err: Option<&str>) -> Node {
    let t = theme();
    let n = col()
        .w_full()
        .grow()
        .items_center()
        .justify_center()
        .gap(12);
    match err {
        Some(e) => n.child(
            text(e)
                .size(13)
                .color(t.red_bright)
                .max_w(520)
                .text_center(),
        ),
        None => n.child(spinner(16.0, t.muted)),
    }
}

/// The Conversation tab, `win` points wide.
pub fn tab(app: &mut SupApp, win: f32) -> Node {
    let Some(v) = app.open() else { return stack() };
    let (pr, err) = (v.pr.clone(), v.err.clone());
    let Some(d) = v.detail.clone() else {
        return waiting(err.as_deref());
    };
    let inner = win.min(crate::detail::MAX_W) - 48.0;
    let left = ((win - inner) / 2.0).round();
    let sidebar = win >= 1020.0;
    let w = if sidebar {
        inner - crate::detail::SIDEBAR_W - 32.0
    } else {
        inner
    };
    let mut laid = std::mem::take(&mut app.conv);
    relayout(app, &mut laid, &pr, &d, left, w, !sidebar, true);
    app.conv = laid;
    app.refind();
    let n = app.conv.pieces.len();
    let scroller = rows(
        "conv",
        n,
        win,
        |this, i| this.conv.pieces.get(i).map_or(1.0, |p| p.h),
        |this, i| {
            let Some(p) = this.conv.pieces.get(i) else {
                return stack();
            };
            crate::piece::draw_marked(this, p, Mark::of(this, i).as_ref())
        },
    );
    let page = stack().w_full().grow().min_h(0).child(scroller.size_full());
    if sidebar {
        let bar = side(&pr, &d)
            .absolute()
            .left(left + w + 32.0)
            .top(25)
            .w(crate::detail::SIDEBAR_W);
        page.child(bar)
    } else {
        page
    }
}

/// The list's preview pane.
pub fn preview(app: &mut SupApp, w: f32) -> Node {
    let t = theme();
    let Some(pr) = app.current_pr() else {
        return stack();
    };
    let kind = crate::list::row_kind(app, &pr);
    let title = pr.title.clone();
    let head = row()
        .w_full()
        .px(24)
        .pt(16)
        .pb(8)
        .gap(12)
        .items_center()
        .child(
            col()
                .grow()
                .min_w(0)
                .gap(4)
                .child(
                    row()
                        .gap(8)
                        .child(
                            text(kind.label())
                                .size(12)
                                .color(t.status_color(kind))
                                .lines(1),
                        )
                        .child(text("·").size(12).color(t.faint))
                        .child(
                            text(format!(
                                "{} #{} · {}",
                                pr.slug(),
                                pr.number,
                                pr.author_login()
                            ))
                            .size(12)
                            .color(t.muted)
                            .shrink(1.0)
                            .min_w(0)
                            .truncate(),
                        ),
                )
                .child(
                    click(
                        text(&pr.title)
                            .size(14.5)
                            .weight(600)
                            .color(t.text_bright)
                            .truncate(),
                        Act::Copy(title, "Copied PR title"),
                    )
                    .hover(move |n| n.color(t.accent)),
                ),
        )
        .child(plain_button("Open", 28.0, Act::OpenPr(PrTab::Conversation)))
        .child(icon_button(
            "close-preview",
            symbol("xmark").size(11).color(t.muted),
            "Close",
            Act::TogglePreview,
        ));
    let page = col().size_full().child(head);
    let Some(d) = app.details.get(&pr.key()).cloned() else {
        return page.child(waiting(None));
    };
    let mut laid = std::mem::take(&mut app.preview_conv);
    relayout(app, &mut laid, &pr, &d, 24.0, w - 49.0, true, false);
    app.preview_conv = laid;
    page.child(
        rows(
            "preview",
            app.preview_conv.pieces.len(),
            w - 1.0,
            |this, i| this.preview_conv.pieces.get(i).map_or(1.0, |p| p.h),
            |this, i| {
                this.preview_conv
                    .pieces
                    .get(i)
                    .map_or_else(stack, |p| crate::piece::draw(this, p))
            },
        )
        .w_full()
        .grow(),
    )
}

pub fn requested(pr: &PR, d: &PrDetail) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for n in d.review_requests.nodes.iter().map(|r| r.name()) {
        if !n.is_empty() && !names.iter().any(|x| x == n) {
            names.push(n.to_string());
        }
    }
    if names.is_empty() && d.review_requests.nodes.is_empty() && d.id.is_empty() {
        names = get_requested_reviewer_names(pr)
            .split_whitespace()
            .map(str::to_string)
            .collect();
    }
    names
}

fn side(pr: &PR, d: &PrDetail) -> Node {
    let t = theme();
    let section = |title: &str, edit: Option<Act>| {
        let head = row()
            .w_full()
            .justify_between()
            .items_center()
            .child(text(title).size(11).weight(600).color(t.muted));
        let head = match edit {
            Some(a) => head.child(
                click(text("Edit").size(11).weight(600).color(t.muted), a)
                    .hover(move |n| n.color(t.text_bright)),
            ),
            None => head,
        };
        col().w_full().gap(10).pb(14).child(head)
    };
    let none = |s: &str| text(s).size(12.5).color(t.faint);
    let reviewer = |name: &str, state: &str, c: Color| {
        row()
            .w_full()
            .h(22)
            .justify_between()
            .items_center()
            .gap(8)
            .child(
                text(name)
                    .size(13)
                    .color(t.text_bright)
                    .truncate()
                    .shrink(1.0)
                    .min_w(0),
            )
            .child(
                text(state)
                    .size(12.5)
                    .weight(if state == "Commented" { 400 } else { 600 })
                    .color(c)
                    .lines(1),
            )
    };
    let mut reviewers = section("REVIEWERS", None);
    let asked = requested(pr, d);
    let done = latest_reviews(d);
    for (name, state) in done.iter().filter(|(n, _)| !asked.contains(n)) {
        let (label, c) = match state.as_str() {
            "APPROVED" => ("Approved", t.green_bright),
            "CHANGES_REQUESTED" => ("Denied", t.red_bright),
            "DISMISSED" => ("Dismissed", t.muted),
            _ => ("Commented", t.muted),
        };
        reviewers = reviewers.child(reviewer(name, label, c));
    }
    for name in &asked {
        reviewers = reviewers.child(reviewer(name, "Pending", t.amber));
    }
    if asked.is_empty() && done.is_empty() {
        reviewers = reviewers.child(none("No reviewers"));
    }
    let mut people = section("ASSIGNEES", None);
    for a in &d.assignees.nodes {
        people = people.child(text(&a.login).size(12.5).color(t.text));
    }
    if d.assignees.nodes.is_empty() {
        people = people.child(none("No one assigned"));
    }
    let mut labels = row().w_full().wrap().gap(6);
    for l in &d.labels.nodes {
        let (bg, fg) = crate::theme::label_colors(&l.color);
        labels = labels.child(
            row()
                .h(22)
                .px(8)
                .items_center()
                .bg(bg)
                .child(text(&l.name).size(11).color(fg).lines(1)),
        );
    }
    if d.labels.nodes.is_empty() {
        labels = labels.child(none("None yet"));
    }
    let rule = || stack().w_full().h(1).mb(14).bg(mix(t.bg, t.divider, 1.0));
    col()
        .child(reviewers)
        .child(rule())
        .child(people)
        .child(rule())
        .child(section("LABELS", Some(Act::EditLabels)).child(labels))
}
