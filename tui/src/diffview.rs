//! The Files tab: diffs as cards with highlighted code and review threads.

use std::collections::{BTreeMap, HashMap};

use sup_core::diffparse::{DiffFile, DiffHunk, DiffLine, DiffLineKind, HighlightSpan, Span};
use sup_core::github::format_byte_size;
use sup_core::model::{PrDetail, ReviewThread, login};
use sup_core::par;

use crate::ansi::{self, ellipsis, fit, pad_left, spaces};
use crate::app::{BinarySizes, plural, rel_time};
use crate::conversation::threads_by_path;
use crate::images::rich_body;
use crate::style::{Attrs, Color, Painter, bold, fg, sty};
use crate::theme::theme;
use crate::ui::{self, NONE};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Layout {
    Auto,
    Split,
    Unified,
}

impl Layout {
    pub fn next(self) -> Layout {
        match self {
            Layout::Auto => Layout::Split,
            Layout::Split => Layout::Unified,
            Layout::Unified => Layout::Auto,
        }
    }

    pub fn split(self, width: usize) -> bool {
        match self {
            Layout::Auto => width >= 150,
            Layout::Split => true,
            Layout::Unified => false,
        }
    }
}

const COLLAPSE_LINES: usize = 1500;
/// Smaller diffs lay out on the calling thread.
const PARALLEL_LINES: usize = 3000;

pub fn is_collapsed(overrides: Option<&HashMap<String, bool>>, f: &DiffFile) -> bool {
    match overrides.and_then(|m| m.get(f.path())) {
        Some(&c) => c,
        None => f.is_generated() || f.line_count() > COLLAPSE_LINES,
    }
}

/// Digits needed for the file's line numbers.
pub fn num_width(f: &DiffFile) -> usize {
    let max = f
        .hunks
        .iter()
        .map(|h| (h.old_start + h.old_count).max(h.new_start + h.new_count))
        .max()
        .unwrap_or(0);
    max.to_string().len().max(3)
}

fn status_color(f: &DiffFile) -> Color {
    let th = theme();
    match f.status.as_str() {
        "added" => th.add_bar,
        "deleted" => th.del_bar,
        "renamed" => th.branch_fg,
        _ => th.thread_border,
    }
}

fn status_badge(f: &DiffFile) -> String {
    bold(status_color(f)).render(f.status_letter())
}

/// Background, changed-word background, gutter bar and line number colors.
struct LineColors {
    bg: Color,
    emph: Color,
    bar: Color,
    num: Color,
}

fn line_colors(kind: DiffLineKind) -> LineColors {
    let th = theme();
    match kind {
        DiffLineKind::Add => LineColors {
            bg: th.add_bg,
            emph: th.add_emph,
            bar: th.add_bar,
            num: th.add_num,
        },
        DiffLineKind::Del => LineColors {
            bg: th.del_bg,
            emph: th.del_emph,
            bar: th.del_bar,
            num: th.del_num,
        },
        _ => LineColors {
            bg: NONE,
            emph: NONE,
            bar: NONE,
            num: th.num_fg,
        },
    }
}

/// A line's highlighted text as rows exactly `width` cells wide, wrapped, or
/// cut with a › when `wrap` is off.
fn render_code(l: &DiffLine, width: usize, wrap: bool, bg: Color, emph_bg: Color) -> Vec<String> {
    let width = width.max(2);
    let cut = !wrap && ansi::width(&l.text) > width;
    let mut code = CodeRows {
        rows: Vec::new(),
        // Room for the text and the codes around a handful of tokens.
        row: String::with_capacity(width + 160),
        run: String::with_capacity(width),
        style: Attrs::default(),
        w: 0,
        width,
        limit: if cut { width - 1 } else { width },
        wrap,
        bg,
        blank: sty(NONE, bg, false, false),
    };
    // Spans are sorted and don't overlap, so one cursor over each is enough.
    let mut spans = l.spans.iter().peekable();
    let mut emph = l.emph.iter().peekable();
    // The style at byte `at`, and where the next one may start.
    let mut style_at = |at: u32| {
        while spans.next_if(|s: &&HighlightSpan| s.end <= at).is_some() {}
        while emph.next_if(|s: &&Span| s.end <= at).is_some() {}
        let until = |start: u32, end: u32| if start <= at { end } else { start };
        let token = spans.peek().copied().copied();
        let mark = emph.peek().copied().copied();
        let next = token
            .map_or(u32::MAX, |s| until(s.start, s.end))
            .min(mark.map_or(u32::MAX, |s| until(s.start, s.end)));
        let token = token.filter(|s| s.start <= at);
        let changed = mark.is_some_and(|s| s.start <= at);
        let attrs = Attrs {
            fg: token.map_or(theme().text, |s| {
                Color::Rgb(s.rgba[0], s.rgba[1], s.rgba[2])
            }),
            bg: if changed { emph_bg } else { bg },
            bold: token.is_some_and(|s| s.bold()),
            italic: token.is_some_and(|s| s.italic()),
            ..Attrs::default()
        };
        (attrs, next)
    };
    let text: &str = &l.text;
    if ansi::is_plain_ascii(text) {
        // One byte, one cell: copy each same-styled stretch in one piece.
        let mut at = 0;
        'line: while at < text.len() {
            let (attrs, next) = style_at(at as u32);
            let end = (next as usize).min(text.len());
            while at < end {
                if !code.make_room(1, attrs) {
                    break 'line;
                }
                let n = (end - at).min(code.limit - code.w);
                code.run.push_str(&text[at..at + n]);
                code.w += n;
                at += n;
            }
        }
    } else {
        let mut at = 0u32;
        for p in ansi::pieces(text) {
            // Stray escape sequences in code show as text would: not at all.
            let (g, gw) = match p {
                ansi::Piece::Text(g, gw) => (g, gw),
                ansi::Piece::Escape(e) => {
                    at += e.len() as u32;
                    continue;
                }
            };
            let (attrs, _) = style_at(at);
            at += g.len() as u32;
            if !code.make_room(gw, attrs) {
                break;
            }
            code.run.push_str(g);
            code.w += gw;
        }
    }
    code.finish(cut)
}

/// The rows `render_code` is filling.
struct CodeRows {
    rows: Vec<String>,
    row: String,
    /// Text in `style` not yet painted into `row`.
    run: String,
    style: Attrs,
    w: usize,
    width: usize,
    /// Cells for text; one less than `width` when the line is cut.
    limit: usize,
    wrap: bool,
    bg: Color,
    blank: &'static Painter,
}

impl CodeRows {
    fn paint(&mut self) {
        self.style.painter().push(&mut self.row, &self.run);
        self.run.clear();
    }

    /// Readies the row for `w` more cells in `style`; false when the line is cut off.
    fn make_room(&mut self, w: usize, style: Attrs) -> bool {
        let full = self.w + w > self.limit;
        if full || style != self.style {
            self.paint();
            self.style = style;
        }
        if full {
            if !self.wrap {
                return false;
            }
            self.blank.push(&mut self.row, &spaces(self.width - self.w));
            let next = String::with_capacity(self.row.len());
            self.rows.push(std::mem::replace(&mut self.row, next));
            self.w = 0;
        }
        true
    }

    fn finish(mut self, cut: bool) -> Vec<String> {
        self.paint();
        if cut {
            // A wide character may have left a one-cell hole before the marker.
            self.blank.push(&mut self.row, &spaces(self.limit - self.w));
            sty(theme().sep_fg, self.bg, false, false).push(&mut self.row, "›");
            self.w = self.width;
        }
        self.blank.push(&mut self.row, &spaces(self.width - self.w));
        self.rows.push(self.row);
        self.rows
    }
}

fn line_no(n: u32, w: usize) -> String {
    if n == 0 {
        spaces(w)
    } else {
        pad_left(&n.to_string(), w)
    }
}

/// Side of the diff and line number a thread hangs off.
type Anchor = (bool, i64);

/// Turns parsed files into lines for the Files tab.
pub struct DiffRenderer<'a> {
    width: usize,
    split: bool,
    wrap: bool,
    pub collapsed: Option<&'a HashMap<String, bool>>,
    /// Lists the files first; the file tree replaces that on wide screens.
    pub summary: bool,
    pub threads: &'a [ReviewThread],
    pub sizes: Option<&'a BinarySizes>,
    pub lines: Vec<String>,
    pub file_marks: Vec<usize>,
    pub thread_marks: Vec<usize>,
}

impl<'a> DiffRenderer<'a> {
    pub fn new(width: usize, split: bool, wrap: bool) -> DiffRenderer<'a> {
        DiffRenderer {
            width,
            split,
            wrap,
            collapsed: None,
            summary: true,
            threads: &[],
            sizes: None,
            lines: Vec::new(),
            file_marks: Vec::new(),
            thread_marks: Vec::new(),
        }
    }

    fn inner(&self) -> usize {
        self.width - 2
    }

    fn emit(&mut self, s: &str) {
        self.lines.push(format!(" {s}"));
    }

    fn row(&mut self, s: &str) {
        let side = fg(theme().border).render("│");
        self.lines
            .push(format!(" {side}{}{side}", fit(s, self.inner())));
    }

    fn threads_for(&self, f: &DiffFile) -> Vec<&'a ReviewThread> {
        self.threads
            .iter()
            .filter(|t| t.path == f.path() || (!f.old_path.is_empty() && t.path == f.old_path))
            .collect()
    }

    pub fn render(&mut self, files: &[DiffFile]) {
        if files.is_empty() {
            return self.emit(&ui::meta().render("No file changes."));
        }
        if self.summary {
            self.file_list(files);
        }
        for (i, (f, ready)) in files.iter().zip(self.render_ahead(files)).enumerate() {
            if i > 0 || self.summary {
                self.lines.push(String::new());
            }
            self.file_marks.push(self.lines.len());
            match ready {
                Some(mut lines) => self.lines.append(&mut lines),
                None => self.file(f),
            }
        }
    }

    /// Big diffs: lays out the files that need no review threads across threads.
    /// Threads stay here, since their markdown and images live on this one.
    fn render_ahead(&self, files: &[DiffFile]) -> Vec<Option<Vec<String>>> {
        let mut ready: Vec<Option<Vec<String>>> = files.iter().map(|_| None).collect();
        if files.iter().map(DiffFile::line_count).sum::<usize>() < PARALLEL_LINES {
            return ready;
        }
        let (width, split, wrap) = (self.width, self.split, self.wrap);
        let (collapsed, sizes) = (self.collapsed, self.sizes);
        let jobs: Vec<_> = files
            .iter()
            .zip(&mut ready)
            .filter(|(f, _)| self.threads_for(f).is_empty())
            .collect();
        let threads = jobs.len();
        par::for_each(jobs.into_iter(), threads, |(f, ready)| {
            let mut one = DiffRenderer::new(width, split, wrap);
            one.collapsed = collapsed;
            one.sizes = sizes;
            one.file(f);
            *ready = Some(one.lines);
        });
        ready
    }

    fn file_list(&mut self, files: &[DiffFile]) {
        let th = theme();
        let adds: usize = files.iter().map(|f| f.additions).sum();
        let dels: usize = files.iter().map(|f| f.deletions).sum();
        let digits = |n: Option<usize>| n.unwrap_or(0).to_string().len() + 1;
        let add_w = digits(files.iter().map(|f| f.additions).max());
        let del_w = digits(files.iter().map(|f| f.deletions).max());
        let left = ui::text_bold().render("Files changed")
            + &ui::muted().render(&format!(" {}", files.len()));
        let right = fg(th.add_bar).render(&format!("+{adds}"))
            + &fg(th.del_bar).render(&format!(" −{dels}"));
        let body: Vec<String> = files
            .iter()
            .map(|f| {
                let threads = self.threads_for(f).len();
                format!(
                    "{}  {} {}  {}{}",
                    status_badge(f),
                    ui::green().render(&pad_left(&format!("+{}", f.additions), add_w)),
                    ui::red().render(&pad_left(&format!("-{}", f.deletions), del_w)),
                    ui::path().render(f.path()),
                    thread_count(threads)
                )
            })
            .collect();
        for l in ui::header_card(&left, &right, &body, self.width, th.border) {
            self.emit(&l);
        }
    }

    fn file(&mut self, f: &DiffFile) {
        let bs = fg(theme().border);
        let threads = self.threads_for(f);
        let mut name = ui::path().render(f.path());
        if f.status == "renamed" && f.old_path != f.new_path {
            name = ui::meta().render(&format!("{} → ", f.old_path)) + &name;
        }
        let title = format!(
            "{} {name}  {} {}{}",
            status_badge(f),
            ui::green().render(&format!("+{}", f.additions)),
            ui::red().render(&format!("-{}", f.deletions)),
            thread_count(threads.len())
        );
        let title = ansi::truncate(&title, self.width.saturating_sub(6).max(1), "…");
        let fill = self.width.saturating_sub(5 + ansi::width(&title));
        self.emit(&format!(
            "{}{title}{}",
            bs.render("╭─ "),
            bs.render(&format!(" {}╮", "─".repeat(fill)))
        ));
        self.file_body(f, &threads);
        self.emit(&bs.render(&format!("╰{}╯", "─".repeat(self.inner()))));
    }

    fn binary_note(&self, f: &DiffFile) -> String {
        let sizes = self.sizes.and_then(|m| m.get(f.path())).copied();
        let sizes = sizes.unwrap_or_default();
        let size = format_byte_size;
        match (f.status.as_str(), sizes.before, sizes.after) {
            ("deleted", Some(b), _) => format!("Binary file removed · {}", size(b)),
            (_, Some(b), Some(a)) => {
                let sign = if a >= b { '+' } else { '−' };
                let change = size(a.abs_diff(b));
                format!("Binary file · {} → {} ({sign}{change})", size(b), size(a))
            }
            (_, Some(n), None) | (_, None, Some(n)) => format!("Binary file · {}", size(n)),
            _ => "Binary file not shown".into(),
        }
    }

    fn file_body(&mut self, f: &DiffFile, threads: &[&ReviewThread]) {
        let note = if f.binary {
            Some(format!("  {}", self.binary_note(f)))
        } else if f.hunks.is_empty() {
            Some("  No content changes".to_string())
        } else if is_collapsed(self.collapsed, f) {
            let why = if f.is_generated() {
                "generated file"
            } else {
                "large diff"
            };
            Some(format!(
                "  ▸ Collapsed: {why} · {} · x to expand",
                plural(f.line_count(), "line")
            ))
        } else {
            None
        };
        if let Some(note) = note {
            return self.row(&ui::meta().render(&note));
        }

        let mut waiting: BTreeMap<Anchor, Vec<&ReviewThread>> = BTreeMap::new();
        for t in threads {
            match t.line {
                Some(line) => waiting
                    .entry((t.diff_side == "LEFT", line))
                    .or_default()
                    .push(t),
                None => {
                    let label = match t.original_line {
                        Some(n) => format!("outdated · was line {n}"),
                        None => "outdated".to_string(),
                    };
                    self.thread(t, &label);
                }
            }
        }

        let nw = num_width(f);
        let mut prev_end = 1;
        for h in &f.hunks {
            self.separator(h.new_start.saturating_sub(prev_end), &h.header);
            prev_end = h.new_start + h.new_count;
            // A one-sided file would leave half the split empty.
            if self.split && f.status != "added" && f.status != "deleted" {
                self.split_hunk(h, nw, &mut waiting);
                continue;
            }
            for l in &h.lines {
                for row in self.unified_rows(l, nw) {
                    self.row(&row);
                }
                if l.kind != DiffLineKind::Del {
                    self.place(&mut waiting, (false, l.new_no.into()));
                }
                if l.kind != DiffLineKind::Add {
                    self.place(&mut waiting, (true, l.old_no.into()));
                }
            }
        }
        // Threads on lines outside the hunks still get shown.
        for ((_, line), threads) in waiting {
            for t in threads {
                self.thread(t, &format!("line {line}"));
            }
        }
    }

    /// Draws the threads waiting for this line.
    fn place(&mut self, waiting: &mut BTreeMap<Anchor, Vec<&ReviewThread>>, at: Anchor) {
        for t in waiting.remove(&at).unwrap_or_default() {
            self.thread(t, "");
        }
    }

    fn separator(&mut self, gap: usize, header: &str) {
        if gap == 0 && header.is_empty() {
            return;
        }
        let mut text = if gap > 0 {
            let noun = if gap == 1 { "line" } else { "lines" };
            format!("  ⋯ {gap} unchanged {noun}")
        } else {
            "  ⋯".to_string()
        };
        if !header.is_empty() {
            text += &format!("   {header}");
        }
        let th = theme();
        let row = sty(th.sep_fg, th.sep_bg, false, false).render(&fit(&text, self.inner()));
        self.row(&row);
    }

    /// One line of code as rows exactly `inner()` wide.
    pub fn unified_rows(&self, l: &DiffLine, nw: usize) -> Vec<String> {
        let nums = format!("{} {}", line_no(l.old_no, nw), line_no(l.new_no, nw));
        self.code_rows(l, &nums, self.inner())
    }

    fn code_rows(&self, l: &DiffLine, nums: &str, width: usize) -> Vec<String> {
        let c = line_colors(l.kind);
        let bar = if c.bar == NONE {
            " ".to_string()
        } else {
            sty(c.bar, c.bg, false, false).render("▌")
        };
        let num = sty(c.num, c.bg, false, false);
        let room = width.saturating_sub(nums.len() + 4);
        render_code(l, room, self.wrap, c.bg, c.emph)
            .into_iter()
            .enumerate()
            .map(|(i, code)| {
                let gutter = if i == 0 {
                    format!(" {nums}  ")
                } else {
                    spaces(nums.len() + 3)
                };
                format!("{bar}{}{code}", num.render(&gutter))
            })
            .collect()
    }

    fn split_hunk(
        &mut self,
        h: &DiffHunk,
        nw: usize,
        waiting: &mut BTreeMap<Anchor, Vec<&ReviewThread>>,
    ) {
        let mut lines = &h.lines[..];
        while let Some(first) = lines.first() {
            let run =
                |lines: &[DiffLine], kind| lines.iter().take_while(|l| l.kind == kind).count();
            let dels = run(lines, DiffLineKind::Del);
            let adds = run(&lines[dels..], DiffLineKind::Add);
            if dels + adds == 0 {
                self.split_row(Some(first), Some(first), nw, waiting);
                lines = &lines[1..];
                continue;
            }
            let (old, rest) = lines.split_at(dels);
            let (new, rest) = rest.split_at(adds);
            for i in 0..dels.max(adds) {
                self.split_row(old.get(i), new.get(i), nw, waiting);
            }
            lines = rest;
        }
    }

    fn split_row(
        &mut self,
        old: Option<&DiffLine>,
        new: Option<&DiffLine>,
        nw: usize,
        waiting: &mut BTreeMap<Anchor, Vec<&ReviewThread>>,
    ) {
        let left_w = (self.inner() - 1) / 2;
        let right_w = self.inner() - 1 - left_w;
        let side = |l: Option<&DiffLine>, no: fn(&DiffLine) -> u32, w: usize| {
            let bg = l.map_or(theme().empty_bg, |l| line_colors(l.kind).bg);
            let blank = sty(NONE, bg, false, false).render(&spaces(w));
            let rows = l.map_or(Vec::new(), |l| self.code_rows(l, &line_no(no(l), nw), w));
            (rows, blank)
        };
        let (left, left_blank) = side(old, |l| l.old_no, left_w);
        let (right, right_blank) = side(new, |l| l.new_no, right_w);
        let div = fg(theme().divider).render("│");
        for i in 0..left.len().max(right.len()) {
            let l = left.get(i).unwrap_or(&left_blank);
            let r = right.get(i).unwrap_or(&right_blank);
            self.row(&format!("{l}{div}{r}"));
        }
        if let Some(l) = old {
            self.place(waiting, (true, l.old_no.into()));
        }
        if let Some(l) = new {
            self.place(waiting, (false, l.new_no.into()));
        }
    }

    /// A review thread as a card inside the file's card.
    fn thread(&mut self, t: &ReviewThread, label: &str) {
        let Some(first) = t.comments.nodes.first() else {
            return;
        };
        let th = theme();
        let muted = ui::muted();
        let width = self.inner() - 4;
        self.thread_marks.push(self.lines.len());

        let who = |c: &sup_core::model::Comment| ui::text_bold().render(login(&c.author));
        let mut left =
            who(first) + &muted.render(&format!(" commented {}", rel_time(first.created_at)));
        if !label.is_empty() {
            left += &muted.render(&format!(" · {label}"));
        }
        let (right, border) = if t.is_resolved {
            (fg(th.add_bar).render("✓ Resolved"), th.border)
        } else {
            (String::new(), th.thread_border)
        };
        let mut body = Vec::new();
        for (i, c) in t.comments.nodes.iter().enumerate() {
            if i > 0 {
                body.push(fg(th.divider).render(&"┄".repeat(width - 4)));
                body.push(who(c) + &muted.render(&format!(" {}", rel_time(c.created_at))));
            }
            let md = rich_body(&c.body, width - 4);
            if md.is_empty() {
                body.push(sty(th.muted, NONE, false, true).render("(empty)"));
            }
            body.extend(md);
        }
        self.row("");
        for l in ui::header_card(&left, &right, &body, width, border) {
            self.row(&format!("  {l}"));
        }
        self.row("");
    }
}

fn thread_count(n: usize) -> String {
    if n == 0 {
        return String::new();
    }
    ui::orange().render(&format!("  ◆ {n}"))
}

/// The Files tab's left column: files under their folders, with the one at
/// the top of the diff highlighted. Each row says which file it stands for.
pub fn file_tree(
    files: &[DiffFile],
    current: Option<usize>,
    d: Option<&PrDetail>,
    width: usize,
    height: usize,
) -> Vec<(String, Option<usize>)> {
    let th = theme();
    let threads = threads_by_path(d);
    let mut rows = Vec::new();
    let mut prev_dir = "";
    let mut current_row = 0;
    for (i, f) in files.iter().enumerate() {
        let (dir, name) = f.path().rsplit_once('/').unwrap_or(("", f.path()));
        if dir != prev_dir && !dir.is_empty() {
            let label = ellipsis(&format!("▾ {dir}"), width - 1);
            rows.push((ui::muted().render(&label), None));
        }
        prev_dir = dir;
        let on = current == Some(i);
        if on {
            current_row = rows.len();
        }
        let bg = if on { th.sel_bg } else { NONE };
        let on_bg = |c: Color, bold: bool| sty(c, bg, bold, false);
        let mut stats = String::new();
        if let Some(n) = threads.get(f.path()) {
            stats += &on_bg(th.thread_border, false).render(&format!("◆{n} "));
        }
        stats += &on_bg(th.add_bar, false).render(&format!("+{}", f.additions));
        stats += &on_bg(th.del_bar, false).render(&format!(" −{}", f.deletions));

        let slot = if on {
            on_bg(th.accent, true).render("▎")
        } else {
            on_bg(NONE, false).render(" ")
        };
        let indent = if dir.is_empty() { "" } else { "  " };
        let room = width.saturating_sub(indent.len() + 6 + ansi::width(&stats));
        let left = format!(
            "{slot}{}{}{}",
            on_bg(th.text, false).render(indent),
            on_bg(status_color(f), true).render(f.status_letter()),
            on_bg(th.text, on).render(&format!(" {}", ellipsis(name, room.max(4))))
        );
        let gap = width.saturating_sub(ansi::width(&left) + ansi::width(&stats) + 1);
        let line = format!(
            "{left}{}{stats}{}",
            on_bg(NONE, false).render(&spaces(gap.max(1))),
            on_bg(NONE, false).render(" ")
        );
        rows.push((ansi::truncate(&line, width, ""), Some(i)));
    }

    let title =
        bold(th.muted).render(" Files ") + &ui::chip(&files.len().to_string(), th.text, th.chip_bg);
    let mut out = vec![(title, None), (String::new(), None)];
    let room = height.saturating_sub(out.len()).max(1);
    // Keep the current file near the middle of a list that doesn't fit.
    let start = if current_row >= room {
        (current_row - room / 2).min(rows.len() - room)
    } else {
        0
    };
    out.extend(rows.into_iter().skip(start).take(room));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_diffs_lay_out_the_same_across_threads() {
        let patch: String = (0..40)
            .map(|i| {
                format!(
                    "diff --git a/f{i}.rs b/f{i}.rs\n--- a/f{i}.rs\n+++ b/f{i}.rs\n@@ -1,100 +1,100 @@\n{}{}",
                    " let kept = \"日本\"; // a long enough line to wrap when narrow\n".repeat(99),
                    "-fn old() {}\n+fn new() {}\n",
                )
            })
            .collect();
        let files = crate::app::parse(&patch);
        assert!(files.iter().map(DiffFile::line_count).sum::<usize>() > PARALLEL_LINES);
        let thread = ReviewThread {
            path: "f3.rs".into(),
            line: Some(1),
            comments: sup_core::model::Nodes {
                nodes: vec![Default::default()],
            },
            ..Default::default()
        };
        let threads = [thread];
        for split in [false, true] {
            let renderer = || {
                let mut r = DiffRenderer::new(60, split, true);
                (r.summary, r.threads) = (false, &threads);
                r
            };
            let mut together = renderer();
            together.render(&files);
            let mut one_by_one = renderer();
            for (i, f) in files.iter().enumerate() {
                if i > 0 {
                    one_by_one.lines.push(String::new());
                }
                one_by_one.file_marks.push(one_by_one.lines.len());
                one_by_one.file(f);
            }
            assert_eq!(together.lines, one_by_one.lines);
            assert_eq!(together.file_marks, one_by_one.file_marks);
            assert_eq!(together.thread_marks, one_by_one.thread_marks);
            assert!(!together.thread_marks.is_empty());
        }
    }
}
