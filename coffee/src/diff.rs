//! The Files tab. Every row's height is worked out up front, so 50,000 lines scroll exactly.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use coffee::*;

use crate::app::{Act, SupApp, ThreadUi, theme};
use crate::conversation::{markdown, plural, rel_time};
use crate::diffparse::{DiffFile, DiffLine, DiffLineKind};
use crate::github::format_byte_size;
use crate::highlight::span_color;
use crate::images::{
    ImageState, diff_file_image_urls, is_previewable_image_path, resolve_diff_refs,
};
use crate::markdown::parse_markdown_cached;
use crate::model::{PrDetail, ReviewThread, login};
use crate::piece::{Look, Mark, Piece, Prim, mono, rows, span, text_node, ui};
use crate::richtext::{Run, Style, advance};
use crate::widgets::*;

const LINE: f32 = 21.0;
const CODE: f32 = 13.0;
const TREE_W: f32 = 244.0;
const NUM_W: f32 = 38.0;
const PAD_RIGHT: f32 = 14.0;

pub enum Row {
    File {
        file: usize,
        collapsed: bool,
        threads: usize,
    },
    Notice(String),
    Picture {
        file: usize,
    },
    Sep {
        gap: usize,
        header: String,
    },
    Unified {
        file: usize,
        hunk: usize,
        line: usize,
    },
    Split {
        file: usize,
        hunk: usize,
        left: Option<usize>,
        right: Option<usize>,
    },
    /// `side`: `Some(true)` under the left half, `Some(false)` the right, `None` across.
    Thread {
        thread: Box<ReviewThread>,
        label: String,
        side: Option<bool>,
        piece: Piece,
    },
    Space,
}

pub enum TreeRow {
    Dir(String),
    File {
        file: usize,
        name: String,
        threads: usize,
    },
}

pub struct DiffState {
    pub files: Arc<Vec<DiffFile>>,
    pub loading: bool,
    pub err: Option<String>,
    /// `None` picks by width.
    pub split: Option<bool>,
    pub wrap: bool,
    pub collapsed: HashMap<String, bool>,
    pub rows: Vec<Row>,
    /// Where each row starts, and after the last one where they end.
    pub tops: Vec<f32>,
    pub file_marks: Vec<usize>,
    pub thread_marks: Vec<usize>,
    pub tree: Vec<TreeRow>,
    pub width: f32,
    pub is_split: bool,
    rows_key: String,
    heights_key: String,
    /// The `files` whose rare characters have been looked up, by address.
    warmed: usize,
    /// The file the tree shows as current.
    pub tree_file: Cell<usize>,
    /// Set while a check of `tree_file` is on its way.
    following: Cell<bool>,
}

/// Names a thread by what a refetch keeps, so state survives data cached without ids.
pub fn thread_key(t: &ReviewThread) -> String {
    let first = t.comments.nodes.first();
    format!(
        "{}:{}:{:?}:{:?}:{}",
        t.path,
        t.diff_side,
        t.original_line,
        first.and_then(|c| c.created_at),
        first.map_or("", |c| login(&c.author)),
    )
}

/// How wide each character of the code font is.
pub struct Widths {
    ascii: [f32; 128],
    /// Set when every ASCII character is as wide as the next.
    mono: Option<f32>,
    style: Style,
}

impl Widths {
    pub fn get() -> std::rc::Rc<Self> {
        thread_local! {
            static LAST: std::cell::RefCell<Option<(Font, std::rc::Rc<Widths>)>> = const { std::cell::RefCell::new(None) };
        }
        let font = crate::fonts::code();
        LAST.with_borrow_mut(|last| {
            if let Some((f, w)) = last
                && *f == font
            {
                return w.clone();
            }
            let style = mono(CODE, Color::WHITE);
            let mut ascii = [0.0; 128];
            for c in 32..127u8 {
                ascii[c as usize] = advance((c as char).encode_utf8(&mut [0; 4]), &style);
            }
            let one = ascii[b'0' as usize];
            let mono = ascii[32..127]
                .iter()
                .all(|w| (w - one).abs() < 0.01)
                .then_some(one);
            let w = std::rc::Rc::new(Widths { ascii, mono, style });
            *last = Some((font, w.clone()));
            w
        })
    }

    fn of(&self, c: char) -> f32 {
        if c.is_ascii() {
            self.ascii[c as usize]
        } else {
            advance(c.encode_utf8(&mut [0; 4]), &self.style)
        }
    }

    pub fn measure(&self, s: &str) -> f32 {
        match self.mono {
            Some(w) if s.is_ascii() => s.len() as f32 * w,
            _ => s.chars().map(|c| self.of(c)).sum(),
        }
    }

    /// Whether `s` surely fits on one line. Looking up a rare character's font takes a millisecond, so that only
    /// happens where it could matter: three columns each is wider than any of them.
    fn fits(&self, s: &str, max: f32) -> bool {
        let plain = s.bytes().filter(u8::is_ascii).count();
        let rare = s.chars().filter(|c| !c.is_ascii()).count();
        self.mono
            .is_some_and(|w| (plain + rare * 3) as f32 * w <= max)
    }

    /// Calls `f` with each visual line's byte range: broken after the last space that fits, else mid-word.
    pub fn lines(&self, s: &str, max: f32, mut f: impl FnMut(usize, usize)) {
        if self.fits(s, max) {
            return f(0, s.len());
        }
        let (mut start, mut w, mut space, mut w_space) = (0, 0.0, None, 0.0);
        for (i, c) in s.char_indices() {
            let cw = self.of(c);
            // A space may hang past the edge.
            if w + cw > max && c != ' ' && i > start {
                match space {
                    Some(at) if at > start && !s[start..at].trim().is_empty() => {
                        f(start, at);
                        start = at;
                        w -= w_space;
                    }
                    _ => {
                        f(start, i);
                        start = i;
                        w = 0.0;
                    }
                }
                space = None;
            }
            w += cw;
            if c == ' ' {
                space = Some(i + 1);
                w_space = w;
            }
        }
        f(start, s.len());
    }

    pub fn count(&self, s: &str, max: f32) -> usize {
        let mut n = 0;
        self.lines(s, max, |_, _| n += 1);
        n
    }
}

impl DiffState {
    pub fn new(files: Option<Arc<Vec<DiffFile>>>, loading: bool) -> Self {
        Self {
            files: files.unwrap_or_default(),
            loading,
            err: None,
            split: None,
            wrap: true,
            collapsed: HashMap::new(),
            rows: Vec::new(),
            tops: vec![0.0],
            file_marks: Vec::new(),
            thread_marks: Vec::new(),
            tree: Vec::new(),
            width: 0.0,
            is_split: false,
            rows_key: String::new(),
            heights_key: String::new(),
            warmed: 0,
            tree_file: Cell::new(0),
            following: Cell::new(false),
        }
    }

    pub fn set_files(&mut self, files: Arc<Vec<DiffFile>>) {
        self.files = files;
    }

    pub fn is_collapsed(&self, f: &DiffFile) -> bool {
        self.collapsed
            .get(f.path())
            .copied()
            .unwrap_or(f.is_generated() || f.line_count() > 1500)
    }

    /// The row at `y`.
    pub fn row_at(&self, y: f32) -> usize {
        self.tops
            .partition_point(|&t| t <= y + 0.5)
            .saturating_sub(1)
            .min(self.rows.len().saturating_sub(1))
    }

    pub fn file_at(&self, y: f32) -> usize {
        let row = self.row_at(y);
        self.file_marks
            .partition_point(|&m| m <= row)
            .saturating_sub(1)
    }

    /// Room for code in one half of a split row.
    fn half_width(&self) -> f32 {
        ((self.width - 1.0) / 2.0 - NUM_W - 22.0 - PAD_RIGHT).max(60.0)
    }

    /// Room for code in a row that takes the whole width. New and deleted files have one number column.
    fn full_width(&self, file: usize) -> f32 {
        (self.width - self.numbers(file) - 22.0 - PAD_RIGHT).max(60.0)
    }

    fn numbers(&self, file: usize) -> f32 {
        if one_sided(&self.files[file]) {
            NUM_W
        } else {
            NUM_W * 2.0
        }
    }

    fn build_rows(&mut self, detail: Option<&PrDetail>) {
        let files = self.files.clone();
        let (mut rows, mut file_marks, mut thread_marks) = (Vec::new(), Vec::new(), Vec::new());
        let mut by_path: HashMap<&str, Vec<&ReviewThread>> = HashMap::new();
        for t in detail.iter().flat_map(|d| &d.review_threads.nodes) {
            if !t.comments.nodes.is_empty() {
                by_path.entry(&t.path).or_default().push(t);
            }
        }
        let card = |t: &ReviewThread, label: String, side: Option<bool>| Row::Thread {
            thread: Box::new(t.clone()),
            label,
            side,
            piece: Piece::default(),
        };
        self.tree.clear();
        let mut last_dir = "";
        for (fi, f) in files.iter().enumerate() {
            let mut threads = by_path.get(f.path()).cloned().unwrap_or_default();
            if !f.old_path.is_empty() && f.old_path != f.path() {
                threads.extend(by_path.get(f.old_path.as_str()).into_iter().flatten());
            }
            let (dir, name) = f.path().rsplit_once('/').unwrap_or(("", f.path()));
            if !dir.is_empty() && dir != last_dir {
                self.tree.push(TreeRow::Dir(dir.to_string()));
            }
            last_dir = dir;
            self.tree.push(TreeRow::File {
                file: fi,
                name: name.to_string(),
                threads: threads.len(),
            });

            if fi > 0 {
                rows.push(Row::Space);
            }
            file_marks.push(rows.len());
            let collapsed = self.is_collapsed(f);
            rows.push(Row::File {
                file: fi,
                collapsed,
                threads: threads.len(),
            });
            let picture =
                is_previewable_image_path(f.path()) || is_previewable_image_path(&f.old_path);
            let hint = "click header or press x to expand";
            if f.binary {
                rows.push(match (picture, collapsed) {
                    (true, true) => Row::Notice(format!("Collapsed (image) — {hint}")),
                    (true, false) => Row::Picture { file: fi },
                    _ => Row::Notice("Binary file not shown".into()),
                });
                continue;
            }
            if f.hunks.is_empty() && !picture {
                rows.push(Row::Notice("No content changes".into()));
                continue;
            }
            if collapsed {
                let why = if f.is_generated() {
                    "generated file"
                } else if picture {
                    "image"
                } else {
                    "large diff"
                };
                rows.push(Row::Notice(format!(
                    "Collapsed ({why}, {} lines) — {hint}",
                    f.line_count()
                )));
                continue;
            }
            if picture {
                rows.push(Row::Picture { file: fi });
            }

            let mut by_line: HashMap<(bool, u32), Vec<&ReviewThread>> = HashMap::new();
            for t in threads {
                match t.line {
                    Some(n) if n > 0 => by_line
                        .entry((t.diff_side == "LEFT", n as u32))
                        .or_default()
                        .push(t),
                    _ => {
                        let label = t
                            .original_line
                            .map_or("Outdated".into(), |l| format!("Outdated · was line {l}"));
                        thread_marks.push(rows.len());
                        rows.push(card(t, label, None));
                    }
                }
            }
            let split = self.is_split && !one_sided(f);
            let base = Path::new(f.path())
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(f.path());
            let mut placed = HashSet::new();
            let mut anchor = |left: bool, no: u32, rows: &mut Vec<Row>| {
                if no == 0 || by_line.is_empty() || !placed.insert((left, no)) {
                    return;
                }
                for t in by_line.get(&(left, no)).into_iter().flatten() {
                    thread_marks.push(rows.len());
                    rows.push(card(t, format!("{base}:{no}"), split.then_some(left)));
                }
            };
            let mut end = 1;
            for (hi, h) in f.hunks.iter().enumerate() {
                let gap = h.new_start.saturating_sub(end);
                if gap > 0 || !h.header.is_empty() {
                    rows.push(Row::Sep {
                        gap,
                        header: h.header.clone(),
                    });
                }
                end = h.new_start + h.new_count;
                let lines = &h.lines;
                if !split {
                    for (li, l) in lines.iter().enumerate() {
                        rows.push(Row::Unified {
                            file: fi,
                            hunk: hi,
                            line: li,
                        });
                        if l.kind != DiffLineKind::Del {
                            anchor(false, l.new_no, &mut rows);
                        }
                        if l.kind != DiffLineKind::Add {
                            anchor(true, l.old_no, &mut rows);
                        }
                    }
                    continue;
                }
                let mut i = 0;
                while i < lines.len() {
                    if lines[i].kind == DiffLineKind::Context {
                        rows.push(Row::Split {
                            file: fi,
                            hunk: hi,
                            left: Some(i),
                            right: Some(i),
                        });
                        anchor(true, lines[i].old_no, &mut rows);
                        anchor(false, lines[i].new_no, &mut rows);
                        i += 1;
                        continue;
                    }
                    let run = |from: usize, kind| {
                        lines[from..].iter().take_while(|l| l.kind == kind).count()
                    };
                    let dels = run(i, DiffLineKind::Del);
                    let adds = run(i + dels, DiffLineKind::Add);
                    for k in 0..dels.max(adds) {
                        let left = (k < dels).then_some(i + k);
                        let right = (k < adds).then_some(i + dels + k);
                        rows.push(Row::Split {
                            file: fi,
                            hunk: hi,
                            left,
                            right,
                        });
                        if let Some(l) = left {
                            anchor(true, lines[l].old_no, &mut rows);
                        }
                        if let Some(r) = right {
                            anchor(false, lines[r].new_no, &mut rows);
                        }
                    }
                    i += dels + adds;
                }
            }
            // Threads on lines outside every hunk still show, at the end of the file.
            let mut rest: Vec<_> = by_line
                .iter()
                .filter(|(k, _)| !placed.contains(k))
                .collect();
            rest.sort_by_key(|((_, no), _)| *no);
            for ((_, no), ts) in rest {
                for t in ts {
                    thread_marks.push(rows.len());
                    rows.push(card(t, format!("Line {no}"), None));
                }
            }
        }
        if !rows.is_empty() {
            rows.push(Row::Space);
        }
        self.rows = rows;
        self.file_marks = file_marks;
        self.thread_marks = thread_marks;
    }

    pub fn line(&self, file: usize, hunk: usize, line: usize) -> &DiffLine {
        &self.files[file].hunks[hunk].lines[line]
    }
}

/// Brings the rows and their heights up to date with everything they depend on.
/// Finds the font of each rare character in the diff, off the main thread. macOS takes about a millisecond for
/// each the first time and then remembers, and a line full of them would hold up the scroll that reaches it.
fn warm_rare(files: Arc<Vec<DiffFile>>) {
    const MOST: usize = 200;
    std::thread::spawn(move || {
        let mut rare = std::collections::BTreeSet::new();
        let lines = files.iter().flat_map(|f| &f.hunks).flat_map(|h| &h.lines);
        for l in lines.filter(|l| !l.text.is_ascii()) {
            rare.extend(l.text.chars().filter(|c| !c.is_ascii()));
            if rare.len() >= MOST {
                break;
            }
        }
        crate::fonts::find_fallbacks(&rare.into_iter().collect::<Vec<_>>(), CODE);
    });
}

fn relayout(app: &mut SupApp, width: f32, cx: &mut Cx) {
    let look = app.look_key();
    let (image_gen, thread_gen) = (app.image_gen, app.thread_gen);
    let Some(v) = app.detail.as_mut() else { return };
    let d = v.detail.clone();
    let diff = &mut v.diff;
    let split = diff.split.unwrap_or(width >= 940.0);
    let detail_ptr = d.as_ref().map_or(0, |d| Arc::as_ptr(d) as usize);
    let mut folds: Vec<_> = diff.collapsed.iter().collect();
    folds.sort();
    let rows_key = format!(
        "{:p}|{detail_ptr}|{split}|{folds:?}",
        Arc::as_ptr(&diff.files)
    );
    let wrap = diff.wrap;
    let heights_key = format!("{rows_key}|{width}|{wrap}|{image_gen}|{thread_gen}|{look}");
    if diff.heights_key == heights_key {
        return;
    }
    // Keep what is at the top where it is.
    let y = cx.scroll_offset("diff").y;
    let (row, file, old_len) = (diff.row_at(y), diff.file_at(y), diff.rows.len());
    let into = y - diff.tops.get(row).copied().unwrap_or(0.0);
    diff.width = width;
    diff.is_split = split;
    if diff.rows_key != rows_key {
        diff.build_rows(d.as_deref());
        diff.rows_key = rows_key;
        let shown = Arc::as_ptr(&diff.files) as usize;
        if std::mem::replace(&mut diff.warmed, shown) != shown {
            warm_rare(diff.files.clone());
        }
    }
    diff.heights_key = heights_key;

    let mut rows = std::mem::take(&mut diff.rows);
    let half = diff.half_width();
    let full: Vec<f32> = (0..diff.files.len()).map(|f| diff.full_width(f)).collect();
    let files = diff.files.clone();
    let cw = Widths::get();
    let count = |file: usize, hunk: usize, line: Option<usize>, code_w: f32| match line {
        Some(l) if wrap => cw.count(&files[file].hunks[hunk].lines[l].text, code_w),
        _ => 1,
    };
    let mut tops = Vec::with_capacity(rows.len() + 1);
    // f64, or a million points of rows would drift.
    let mut y_at = 0.0f64;
    for r in &mut rows {
        tops.push(y_at as f32);
        let h = match r {
            Row::File { .. } => 32.0,
            Row::Notice(_) => 44.0,
            Row::Picture { file } => picture_height(app, *file, width),
            Row::Sep { .. } => 22.0,
            Row::Space => 14.0,
            Row::Unified { file, hunk, line } => {
                count(*file, *hunk, Some(*line), full[*file]) as f32 * LINE
            }
            Row::Split {
                file,
                hunk,
                left,
                right,
            } => {
                count(*file, *hunk, *left, half).max(count(*file, *hunk, *right, half)) as f32
                    * LINE
            }
            Row::Thread {
                thread,
                label,
                side,
                piece,
            } => {
                let w = if side.is_some() {
                    ((width - 1.0) / 2.0).floor()
                } else {
                    width
                };
                *piece = thread_piece(app, thread, label, w);
                if *side == Some(false) {
                    piece.shift(width - w, 0.0);
                }
                piece.h
            }
        };
        y_at += h as f64;
    }
    tops.push(y_at as f32);
    let Some(v) = app.detail.as_mut() else { return };
    let diff = &mut v.diff;
    let same = rows.len() == old_len;
    diff.rows = rows;
    diff.tops = tops;
    if y > 0.0 {
        let to = match same {
            true => diff.tops[row] + into,
            false => diff.file_marks.get(file).map_or(0.0, |&m| diff.tops[m]),
        };
        if (to - y).abs() > 0.5 {
            cx.scroll_to("diff", pt(0.0, to), false);
        }
    }
}

fn thread_piece(app: &SupApp, th: &ReviewThread, label: &str, w: f32) -> Piece {
    let t = theme();
    let key = thread_key(th);
    let blank = ThreadUi::default();
    let state = app
        .open()
        .and_then(|v| app.threads.get(&format!("{}\n{key}", v.pr.key())))
        .unwrap_or(&blank);
    let n = th.comments.nodes.len();
    let toggle = Act::ToggleThread(key.clone());
    let tw = (w - 32.0).min(760.0);
    if state.collapsed.unwrap_or(th.is_resolved) {
        let mut p = Piece::space(40.0);
        p.rect(0.0, 0.0, w, 40.0, t.surface);
        p.button(0.0, 0.0, w, 40.0, "", Look::Hit, toggle);
        p.icon("chevron.right", 16.0, 16.0, 8.0, t.muted);
        let first = &th.comments.nodes[0];
        let body = first.body.split_whitespace().collect::<Vec<_>>().join(" ");
        p.line(
            32.0,
            10.0,
            20.0,
            w - 48.0,
            &[
                span(login(&first.author), ui(12.0, t.text).weight(600)),
                span(
                    if th.is_resolved { "  Resolved" } else { "" },
                    ui(12.0, t.green_bright),
                ),
                span(format!("  {}  ", plural(n, "comment")), ui(12.0, t.muted)),
                span(body, ui(12.0, t.faint)),
            ],
        );
        return p;
    }
    let mut out = Vec::new();
    let mut head = Piece::space(34.0);
    let mut parts = vec![span(label, mono(11.5, t.muted))];
    if th.is_resolved {
        parts.push(span("  Resolved", ui(11.5, t.green_bright)));
    }
    head.line(0.0, 10.0, 18.0, tw - 90.0, &parts);
    head.button(tw - 72.0, 8.0, 72.0, 22.0, "Collapse", Look::Quiet, toggle);
    out.push(head);
    for (i, c) in th.comments.nodes.iter().enumerate() {
        out.push(Piece::space(if i == 0 { 2.0 } else { 12.0 }));
        let mut by = Piece::space(20.0);
        by.line(
            0.0,
            0.0,
            20.0,
            tw,
            &[
                span(login(&c.author), ui(12.0, t.text_bright).weight(600)),
                span(format!("  {}", rel_time(c.created_at)), ui(12.0, t.muted)),
            ],
        );
        out.push(by);
        out.push(Piece::space(3.0));
        out.extend(markdown(app, &parse_markdown_cached(&c.body).blocks, tw));
    }
    // A thread cached without its id can't be answered until it is fetched again.
    if !th.id.is_empty() {
        let st = ui(13.0, t.text);
        let lines = crate::richtext::wrap(&[span(state.reply.clone(), st)], tw - 26.0)
            .len()
            .clamp(1, 8);
        let h = lines as f32 * 18.0 + 16.0;
        let mut p = Piece::space(h + 12.0 + 38.0);
        p.prims.push(Prim::Reply {
            thread: key.clone(),
            x: 0.0,
            y: 12.0,
            w: tw,
            h,
        });
        let y = h + 20.0;
        let ready = !state.reply.trim().is_empty() && !state.sending;
        let look = if ready { Look::Primary } else { Look::Off };
        let label = if state.sending { "Sending…" } else { "Reply" };
        p.button(0.0, y, 72.0, 26.0, label, look, Act::SendReply(key.clone()));
        let label = match (state.resolving, th.is_resolved) {
            (true, _) => "Saving…",
            (_, true) => "Unresolve",
            _ => "Resolve",
        };
        let look = if state.resolving {
            Look::Off
        } else {
            Look::Outline
        };
        p.button(
            80.0,
            y,
            88.0,
            26.0,
            label,
            look,
            Act::Resolve(key, !th.is_resolved),
        );
        p.line_end(tw, y, 26.0, &[span("⌘↵ to reply", ui(11.0, t.faint))]);
        out.push(p);
    }
    out.push(Piece::space(12.0));
    let mut p = Piece::joined(out);
    p.shift(16.0, 0.0);
    let back = [
        Prim::Rect {
            x: 0.0,
            y: 0.0,
            w,
            h: p.h,
            color: t.surface,
            radius: [0.0; 4],
            border: None,
        },
        Prim::Rect {
            x: 0.0,
            y: 0.0,
            w,
            h: 1.0,
            color: t.divider,
            radius: [0.0; 4],
            border: None,
        },
        Prim::Rect {
            x: 0.0,
            y: p.h - 1.0,
            w,
            h: 1.0,
            color: t.divider,
            radius: [0.0; 4],
            border: None,
        },
    ];
    p.prims.splice(0..0, back);
    p
}

// ---- Pictures ----

fn pictures(app: &SupApp, file: usize) -> Vec<(&'static str, String)> {
    let Some(v) = app.detail.as_ref() else {
        return Vec::new();
    };
    let Some(f) = v.diff.files.get(file) else {
        return Vec::new();
    };
    let (base, head) = resolve_diff_refs(&v.pr, v.detail.as_deref());
    let (before, after) = diff_file_image_urls(&v.pr, &base, &head, f, app.demo);
    let both = before.is_some() && after.is_some();
    let before = before.map(|u| (if both { "Before" } else { "Deleted" }, u));
    let after = after.map(|u| (if both { "After" } else { "Added" }, u));
    before.into_iter().chain(after).collect()
}

fn picture_box(app: &SupApp, key: &str, max: f32) -> (f32, f32) {
    match app.images.get(key) {
        Some(ImageState::Ready(p)) => {
            let k = (max / p.w).min(360.0 / p.h).min(1.0);
            ((p.w * k).round().max(1.0), (p.h * k).round().max(1.0))
        }
        _ => (max.min(320.0), 160.0),
    }
}

fn picture_height(app: &SupApp, file: usize, width: f32) -> f32 {
    let pics = pictures(app, file);
    let max = width / pics.len().max(1) as f32 - 48.0;
    pics.iter()
        .map(|(_, k)| picture_box(app, k, max).1)
        .fold(0.0, f32::max)
        + 56.0
}

fn picture_row(app: &SupApp, file: usize, width: f32) -> Node {
    let t = theme();
    let pics = pictures(app, file);
    let each = width / pics.len().max(1) as f32;
    let sizes = app.open().and_then(|v| {
        app.binary_sizes
            .get(&v.pr.key())?
            .get(v.diff.files.get(file)?.path())
    });
    let mut out = Piece::default();
    for (i, (label, key)) in pics.iter().enumerate() {
        let (w, h) = picture_box(app, key, each - 48.0);
        let x = i as f32 * each + 24.0;
        let bytes = sizes.and_then(|s| {
            if matches!(*label, "Before" | "Deleted") {
                s.before
            } else {
                s.after
            }
        });
        let px = match app.images.get(key) {
            Some(ImageState::Ready(p)) => format!("  {} × {}", p.w, p.h),
            _ => String::new(),
        };
        let size = bytes.map_or(String::new(), |b| format!("  {}", format_byte_size(b)));
        let c = if matches!(*label, "Before" | "Deleted") {
            t.red_bright
        } else {
            t.green_bright
        };
        out.line(
            x,
            12.0,
            18.0,
            each - 48.0,
            &[
                span(*label, ui(12.0, c).weight(600)),
                span(format!("{px}{size}"), ui(12.0, t.muted)),
            ],
        );
        out.prims.push(Prim::Image {
            key: key.clone(),
            x,
            y: 38.0,
            w,
            h,
        });
    }
    crate::piece::draw(app, &out)
}

// ---- Lines ----

/// One side of a line, its colours and word changes, placed on `out`.
fn code(
    mut out: Node,
    l: &DiffLine,
    x: f32,
    max: f32,
    wrap: bool,
    cw: &Widths,
    mark: Option<&Mark>,
) -> Node {
    let t = theme();
    let emph = if l.kind == DiffLineKind::Del {
        t.del_emph
    } else {
        t.add_emph
    };
    let s: &str = &l.text;
    let base = mono(CODE, t.text);
    let mut y = 0.0;
    let mut nodes = Vec::new();
    let mut boxes: Vec<_> = l
        .emph
        .iter()
        .map(|e| (e.start as usize, e.end as usize, emph))
        .collect();
    if let Some(m) = mark {
        boxes.extend(m.ranges(s).into_iter().map(|(a, b)| (a, b, m.color)));
    }
    let mut draw = |a: usize, b: usize| {
        for (ea, eb, color) in &boxes {
            let (ea, eb) = ((*ea).max(a), (*eb).min(b));
            if ea < eb {
                let ex = x + cw.measure(&s[a..ea]);
                let w = cw.measure(&s[ea..eb]);
                nodes.push(
                    stack()
                        .absolute()
                        .left(ex)
                        .top(y + 2.0)
                        .w(w)
                        .h(LINE - 4.0)
                        .rounded(2)
                        .bg(*color),
                );
            }
        }
        let (mut at, mut px) = (a, x);
        let mut put = |from: usize, to: usize, style: Style| {
            let part = &s[from..to];
            let body = part.trim_start_matches(' ');
            let dx = cw.measure(&part[..part.len() - body.len()]);
            // Rare characters are measured in the run that draws them, so their font is looked up once.
            let w = match part.is_ascii() {
                true => cw.measure(part),
                false => dx + advance(body, &style),
            };
            if !body.trim_end().is_empty() {
                let run = Run {
                    x: 0.0,
                    w: w - dx,
                    text: body.trim_end().to_string(),
                    style,
                    link: None,
                };
                nodes.push(text_node(px + dx, y, LINE, &run));
            }
            px += w;
        };
        let first = l.spans.partition_point(|h| h.end as usize <= a);
        for h in &l.spans[first..] {
            let (ha, hb) = ((h.start as usize).max(at), (h.end as usize).min(b));
            if h.start as usize >= b {
                break;
            }
            if ha >= hb {
                continue;
            }
            if at < ha {
                put(at, ha, base);
            }
            let weight = if h.bold() { 700 } else { 400 };
            put(
                ha,
                hb,
                Style {
                    color: span_color(h),
                    italic: h.italic(),
                    weight,
                    ..base
                },
            );
            at = hb;
        }
        if at < b {
            put(at, b, base);
        }
        y += LINE;
    };
    if wrap {
        cw.lines(s, max, &mut draw);
    } else {
        // Only what can show: a minified line can be megabytes long.
        let mut end = (max / cw.of('0').max(1.0)) as usize + 2;
        end = end.min(s.len());
        while !s.is_char_boundary(end) {
            end += 1;
        }
        draw(0, end);
    }
    for n in nodes {
        out = out.child(n);
    }
    out
}

fn number(n: u32, right: f32, c: Color) -> Option<Node> {
    if n == 0 {
        return None;
    }
    let s = n.to_string();
    let style = mono(11.0, c);
    let w = advance(&s, &style);
    Some(text_node(
        right - w,
        0.0,
        LINE,
        &Run {
            x: 0.0,
            w,
            text: s,
            style,
            link: None,
        },
    ))
}

fn sign(kind: DiffLineKind, x: f32, c: Color) -> Option<Node> {
    let s = match kind {
        DiffLineKind::Add => "+",
        DiffLineKind::Del => "−",
        DiffLineKind::Context => return None,
    };
    let run = Run {
        x: 0.0,
        w: 8.0,
        text: s.into(),
        style: mono(CODE, c),
        link: None,
    };
    Some(text_node(x, 0.0, LINE, &run))
}

/// Moves the tree's highlight when scrolling reaches another file. Called as rows come into view: listening to
/// the scroll would rebuild the page every frame.
fn follow(app: &SupApp, d: &DiffState) {
    let Some(me) = app.me.filter(|_| !d.following.replace(true)) else {
        return;
    };
    on_main(move |cx| {
        me.update_if(cx, SupApp::reached_file);
    });
}

impl SupApp {
    fn reached_file(&mut self, cx: &mut Cx) -> bool {
        let y = cx.scroll_offset("diff").y;
        let Some(d) = self.detail.as_ref().map(|v| &v.diff) else {
            return false;
        };
        d.following.set(false);
        if !self.detail_open
            || d.files.is_empty()
            || std::mem::replace(&mut self.followed_y, y) == y
        {
            return false;
        }
        let moved = d.file_at(y + 1.0) != d.tree_file.get();
        // The last few points of a scroll may bring no new row. Its render picks the file.
        let rest = Duration::from_millis(120);
        self.follow_timer = Some(cx.after(rest, &cx.entity::<Self>(), |_, _| {}));
        moved
    }
}

fn draw_row(app: &SupApp, i: usize) -> Node {
    let t = theme();
    let Some(v) = app.open() else { return stack() };
    let d = &v.diff;
    let Some(r) = d.rows.get(i) else {
        return stack();
    };
    follow(app, d);
    let n = stack().size_full();
    let cw = Widths::get();
    let mark = Mark::of(app, i);
    let mark = mark.as_ref();
    let paint = |l: &DiffLine| match l.kind {
        DiffLineKind::Add => (t.add_bg, t.add_num),
        DiffLineKind::Del => (t.del_bg, t.del_num),
        DiffLineKind::Context => (Color::TRANSPARENT, t.faint),
    };
    match r {
        Row::Space => n,
        Row::Thread { piece, .. } => crate::piece::draw_marked(app, piece, mark),
        Row::Picture { file } => picture_row(app, *file, d.width),
        Row::Notice(s) => n.child(
            text(s)
                .size(12.5)
                .color(t.muted)
                .absolute()
                .left(24)
                .top(13)
                .lines(1),
        ),
        Row::Sep { gap, header } => {
            let label = match gap {
                0 => String::new(),
                1 => "1 unchanged line".into(),
                n => format!("{n} unchanged lines"),
            };
            let mut p = Piece::space(22.0);
            let mut x = 16.0;
            if *gap > 0 {
                p.icon("arrow.up.and.down", x, 6.0, 9.0, t.sep_fg);
                x = p.line(
                    x + 14.0,
                    0.0,
                    22.0,
                    400.0,
                    &[span(label, mono(11.0, t.sep_fg))],
                ) + 20.0;
            }
            p.line(
                x,
                0.0,
                22.0,
                d.width - x - 16.0,
                &[span(header.clone(), mono(11.0, t.sep_fg))],
            );
            crate::piece::draw(app, &p).bg(t.sep_bg)
        }
        Row::File {
            file,
            collapsed,
            threads,
        } => file_header(d, *file, *collapsed, *threads),
        Row::Unified { file, hunk, line } => {
            let l = d.line(*file, *hunk, *line);
            let (bg, num) = paint(l);
            let x = d.numbers(*file);
            let n = n
                .bg(bg)
                .clip()
                .child(number(
                    if x > NUM_W || l.new_no == 0 {
                        l.old_no
                    } else {
                        0
                    },
                    NUM_W,
                    num,
                ))
                .child(number(l.new_no, x, num))
                .child(sign(l.kind, x + 8.0, num));
            code(n, l, x + 22.0, d.full_width(*file), d.wrap, &cw, mark)
        }
        Row::Split {
            file,
            hunk,
            left,
            right,
        } => {
            let half = ((d.width - 1.0) / 2.0).floor();
            let side = |at: Option<usize>, left: bool| {
                let w = if left { half } else { d.width - half - 1.0 };
                let b = stack().w(w).h_full().clip();
                let Some(at) = at else {
                    return b.bg(t.empty_bg);
                };
                let l = d.line(*file, *hunk, at);
                let (bg, num) = paint(l);
                let no = if left { l.old_no } else { l.new_no };
                let b =
                    b.bg(bg)
                        .child(number(no, NUM_W, num))
                        .child(sign(l.kind, NUM_W + 8.0, num));
                code(b, l, NUM_W + 22.0, d.half_width(), d.wrap, &cw, mark)
            };
            row()
                .size_full()
                .child(side(*left, true))
                .child(stack().w(1).h_full().bg(t.border))
                .child(side(*right, false))
        }
    }
}

/// A file with nothing on one side is never split.
fn one_sided(f: &DiffFile) -> bool {
    f.status == "added" || f.status == "deleted"
}

fn status_mark(f: &DiffFile) -> (&'static str, Color) {
    let t = theme();
    let c = match f.status.as_str() {
        "added" => t.green_bright,
        "deleted" => t.red_bright,
        "renamed" => t.purple,
        _ => t.amber,
    };
    (f.status_letter(), c)
}

fn file_header(d: &DiffState, file: usize, collapsed: bool, threads: usize) -> Node {
    let t = theme();
    let f = &d.files[file];
    let (letter, c) = status_mark(f);
    let path = match f.status == "renamed" && !f.old_path.is_empty() && f.old_path != f.new_path {
        true => format!("{} → {}", f.old_path, f.new_path),
        false => f.path().to_string(),
    };
    let code = crate::fonts::code();
    let copy = f.path().to_string();
    let n = row()
        .size_full()
        .px(16)
        .gap(9)
        .items_center()
        .bg(t.surface)
        .border_b(1.0, t.border)
        .child(
            symbol(if collapsed {
                "chevron.right"
            } else {
                "chevron.down"
            })
            .size(7)
            .weight(700)
            .color(t.muted)
            .w(9),
        )
        .child(
            row()
                .w(16)
                .h(16)
                .rounded(3)
                .items_center()
                .justify_center()
                .bg(t.chip_bg)
                .child(text(letter).size(10.5).weight(700).font(code).color(c)),
        )
        .child(
            text(path)
                .size(12)
                .weight(600)
                .font(code)
                .color(t.text_bright)
                .truncate()
                .shrink(1.0)
                .min_w(0),
        )
        .child(spacer());
    let n = if threads > 0 {
        n.child(symbol("bubble").size(10).color(t.muted))
            .child(text(threads).size(11).color(t.muted))
    } else {
        n
    };
    let n = n
        .child((f.additions > 0).then(|| {
            text(format!("+{}", f.additions))
                .size(12)
                .font(code)
                .color(t.green_bright)
                .lines(1)
        }))
        .child((f.deletions > 0).then(|| {
            text(format!("−{}", f.deletions))
                .size(12)
                .font(code)
                .color(t.red_bright)
                .lines(1)
        }));
    click(n, Act::ToggleFile(file))
        .hover(move |n| n.bg(t.surface_alt))
        .on_right_click(move |_: &mut SupApp, _, cx| {
            let path = copy.clone();
            let m = Menu::new("").action("Copy Path", move |this: &mut SupApp, _, cx| {
                this.run(Act::Copy(path.clone(), "Copied file path"), cx);
            });
            cx.context_menu(m);
        })
}

// ---- The tab ----

fn toolbar(app: &SupApp) -> Node {
    let t = theme();
    let Some(v) = app.open() else { return stack() };
    let d = &v.diff;
    let small = |s: &str, c: Color| text(s).size(11.5).color(c).lines(1);
    let name = |s: &str| {
        small(s, t.text_secondary)
            .font(crate::fonts::code())
            .truncate()
            .max_w(300)
    };
    let mut left = row().gap(8).items_center();
    let head = v
        .detail
        .as_ref()
        .map_or(v.pr.head_ref_name.as_str(), |d| &d.head_ref_name);
    let base = v.detail.as_ref().map_or("", |d| d.base_ref_name.as_str());
    if d.is_split && !base.is_empty() {
        left = left
            .child(small("Before", t.muted))
            .child(name(base))
            .child(small("·", t.faint))
            .child(small("After", t.muted))
            .child(name(head));
    } else {
        left = left.child(small(&plural(d.files.len(), "file"), t.muted));
    }
    let wrap = row()
        .h(26)
        .px(8)
        .gap(6)
        .rounded(7)
        .items_center()
        .child(symbol("checkmark").size(8).weight(700).color(if d.wrap {
            t.text
        } else {
            Color::TRANSPARENT
        }))
        .child(
            text("Wrap")
                .size(12.5)
                .color(if d.wrap { t.text } else { t.muted }),
        );
    let layout = segmented(
        &[
            ("Split", d.is_split, Act::SetSplit(true)),
            ("Unified", !d.is_split, Act::SetSplit(false)),
        ],
        66.0,
        24.0,
    );
    row()
        .w_full()
        .h(40)
        .shrink(0.0)
        .px(24)
        .items_center()
        .justify_between()
        .border_b(1.0, t.border)
        .child(left)
        .child(
            row()
                .gap(12)
                .items_center()
                .child(layout)
                .child(click(wrap, Act::ToggleWrap).hover(move |n| n.bg(t.surface_hover))),
        )
}

fn tree_row(app: &SupApp, i: usize, on: usize) -> Node {
    let t = theme();
    let Some(d) = app.open().map(|v| &v.diff) else {
        return row();
    };
    let n = row().w_full().h(30).px(24).gap(7).items_center();
    match d.tree.get(i) {
        Some(TreeRow::Dir(dir)) => n.child(
            text(dir)
                .size(11.5)
                .color(t.muted)
                .truncate()
                .shrink(1.0)
                .min_w(0)
                .tooltip(dir),
        ),
        Some(TreeRow::File {
            file,
            name,
            threads,
        }) => {
            let f = &d.files[*file];
            let (letter, c) = status_mark(f);
            let code = crate::fonts::code();
            let on = *file == on;
            let n = n
                .pr(12)
                .when(on, |n| n.bg(t.row_selected))
                .child(
                    text(letter)
                        .size(10)
                        .weight(700)
                        .font(code)
                        .color(c)
                        .lines(1),
                )
                .child(
                    text(name)
                        .size(12)
                        .color(if on { t.text_bright } else { t.text_secondary })
                        .truncate()
                        .grow()
                        .min_w(0),
                );
            let n = if *threads > 0 {
                n.child(
                    row()
                        .gap(2)
                        .items_center()
                        .child(symbol("bubble").size(9).color(t.muted))
                        .child(text(threads).size(10.5).color(t.muted).lines(1)),
                )
            } else {
                n
            };
            let n = n
                .child((f.additions > 0).then(|| {
                    text(format!("+{}", f.additions))
                        .size(10.5)
                        .font(code)
                        .color(t.green_bright)
                        .lines(1)
                }))
                .child((f.deletions > 0).then(|| {
                    text(format!("−{}", f.deletions))
                        .size(10.5)
                        .font(code)
                        .color(t.red_bright)
                        .lines(1)
                }));
            click(n, Act::JumpFile(*file)).hover(move |n| n.bg(t.surface_hover))
        }
        None => n,
    }
}

/// Coffee frees a font once no text uses it, and setting it up again costs 3 ms of the scroll that brings
/// a file's header back.
fn keep_header_fonts() -> Node {
    let code = crate::fonts::code();
    let one = |size: f32, weight| text("0").size(size).weight(weight).font(code);
    stack()
        .absolute()
        .size(0)
        .invisible()
        .child(one(12.0, 600))
        .child(one(12.0, 400))
        .child(one(11.0, 400))
        .child(one(10.5, 700))
}

pub fn tab(app: &mut SupApp, size: Size, cx: &mut Cx) -> Node {
    let t = theme();
    let show_tree = size.w >= 900.0 && app.open().is_some_and(|v| !v.diff.files.is_empty());
    let width = if show_tree { size.w - TREE_W } else { size.w };
    relayout(app, width, cx);
    let Some(v) = app.open() else { return stack() };
    let d = &v.diff;
    let page = col().w_full().grow().min_h(0).child(toolbar(app));
    if d.files.is_empty() {
        let n = col().w_full().grow().items_center().justify_center();
        return page.child(match (&d.err, d.loading) {
            (Some(e), _) => n.child(
                text(e)
                    .size(13)
                    .color(t.red_bright)
                    .max_w(520)
                    .text_center(),
            ),
            (_, true) => n.child(spinner(16.0, t.muted)),
            _ => n.child(text("No files changed").size(13).color(t.muted)),
        });
    }
    let on = d.file_at(cx.scroll_offset("diff").y + 1.0);
    let tree = show_tree.then(|| {
        if d.tree_file.replace(on) != on
            && let Some(i) = d
                .tree
                .iter()
                .position(|r| matches!(r, TreeRow::File { file, .. } if *file == on))
        {
            crate::app::reveal(cx, "tree", i as f32 * 30.0, 30.0);
        }
        col()
            .w(TREE_W)
            .h_full()
            .shrink(0.0)
            .bg(t.surface)
            .border_r(1.0, t.border)
            .child(
                row().h(36).px(24).items_center().child(
                    text("FILES")
                        .size(10.5)
                        .weight(600)
                        .tracking(0.4)
                        .color(t.muted),
                ),
            )
            .child(
                list(d.tree.len())
                    .key("tree")
                    .w_full()
                    .grow()
                    .item_height(30)
                    .item(move |this: &SupApp, i| tree_row(this, i, on)),
            )
    });
    let n = d.rows.len();
    let height = |this: &SupApp, i: usize| {
        this.detail
            .as_ref()
            .map_or(1.0, |v| match v.diff.tops.get(i..i + 2) {
                Some(t) => t[1] - t[0],
                None => 1.0,
            })
    };
    let lines = rows("diff", n, width, height, draw_row).w(width).h_full();
    page.child(keep_header_fonts()).child(
        row()
            .w_full()
            .grow()
            .min_h(0)
            .child(tree)
            .child(col().w(width).h_full().bg(t.diff_bg()).child(lines)),
    )
}

impl DiffState {
    pub fn find(&self, has: &dyn Fn(&str) -> bool) -> Vec<usize> {
        let line = |f: usize, h: usize, l: usize| has(&self.line(f, h, l).text);
        let hit = |r: &Row| match r {
            Row::File { file, .. } => has(self.files[*file].path()),
            Row::Unified {
                file,
                hunk,
                line: l,
            } => line(*file, *hunk, *l),
            Row::Split {
                file,
                hunk,
                left,
                right,
            } => {
                left.is_some_and(|l| line(*file, *hunk, l))
                    || right.is_some_and(|r| line(*file, *hunk, r))
            }
            Row::Thread { piece, .. } => has(&piece.text()),
            _ => false,
        };
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| hit(r))
            .map(|(i, _)| i)
            .collect()
    }
}
