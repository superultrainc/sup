//! Renders GitHub markdown to styled terminal lines, laid out like the Go app's glamour renderer.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use pulldown_cmark::{Alignment, Event, Options, Parser, Tag, TagEnd, TextMergeStream};
use sup_core::diffparse::{DiffFile, DiffHunk, DiffLine, DiffLineKind};
use sup_core::highlight::highlight_file;

use crate::ansi;
use crate::style::{Attrs, Color, idx, rgb};
use crate::theme::{is_light, theme};

const CACHE_LIMIT: usize = 2000;
/// Quotes and lists nested deeper than this stop indenting, so hostile input stays cheap.
const MAX_DEPTH: usize = 16;

type Cache = HashMap<(usize, String), Rc<[String]>>;

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::default();
}

/// `body` as lines at most `width` cells wide, memoized.
pub fn markdown_lines(body: &str, width: usize) -> Rc<[String]> {
    let key = (width, body.to_string());
    if let Some(hit) = CACHE.with_borrow(|c| c.get(&key).cloned()) {
        return hit;
    }
    let lines: Rc<[String]> = render(body, width).into();
    CACHE.with_borrow_mut(|c| {
        if c.len() >= CACHE_LIMIT {
            c.clear();
        }
        c.insert(key, lines.clone());
    });
    lines
}

/// One grapheme cluster with its style; `\n` ends a line.
#[derive(Clone)]
struct Ch {
    g: String,
    w: usize,
    a: Attrs,
}

type Buf = Vec<Ch>;

fn newline() -> Ch {
    Ch {
        g: "\n".into(),
        w: 0,
        a: Attrs::default(),
    }
}

fn is_newline(c: &Ch) -> bool {
    c.g == "\n"
}

fn is_space(c: &Ch) -> bool {
    c.g == " "
}

/// The only way text enters a buffer: control characters (decoded entities included) stop here.
fn push(buf: &mut Buf, s: &str, a: Attrs) {
    let mut clean = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\t' => clean.push_str("    "),
            '\n' => clean.push('\n'),
            c if c.is_control() => {}
            c => clean.push(c),
        }
    }
    for p in ansi::pieces(&clean) {
        if let ansi::Piece::Text(g, w) = p {
            buf.push(Ch {
                g: g.to_string(),
                w,
                a,
            });
        }
    }
}

fn width_of(chs: &[Ch]) -> usize {
    chs.iter().map(|c| c.w).sum()
}

/// Greedy word wrap. Words also break after `-`; ones wider than a line break after punctuation, then anywhere.
fn wrap(buf: &[Ch], limit: usize) -> Vec<Buf> {
    let limit = limit.max(1);
    let mut out = Vec::new();
    for hard in buf.split(is_newline) {
        let mut line: Buf = Vec::new();
        let mut used = 0;
        let mut i = 0;
        while i < hard.len() {
            let gap_start = i;
            while i < hard.len() && is_space(&hard[i]) {
                i += 1;
            }
            let gap = &hard[gap_start..i];
            let start = i;
            while i < hard.len() && !is_space(&hard[i]) {
                i += 1;
                if hard[i - 1].g == "-" {
                    break;
                }
            }
            let word = &hard[start..i];
            let chip = |c: &&Ch| c.a.bg != Color::None;
            // Padding inside a code chip stays with the chip when the line breaks beside it.
            let tail = gap.iter().take_while(chip).count();
            let lead = gap[tail..].iter().rev().take_while(chip).count();
            if word.is_empty() {
                let fits = tail.min(limit.saturating_sub(used));
                line.extend_from_slice(&gap[..fits]);
                break;
            }
            let mut gap = gap;
            for chunk in chunks(word, limit) {
                let w = width_of(chunk);
                if !line.is_empty() && used + width_of(gap) + w > limit {
                    let fits = tail.min(limit.saturating_sub(used)).min(gap.len());
                    line.extend_from_slice(&gap[..fits]);
                    out.push(std::mem::take(&mut line));
                    used = 0;
                    let pad = lead.min(limit.saturating_sub(w)).min(gap.len());
                    gap = &gap[gap.len() - pad..];
                }
                used += width_of(gap) + w;
                line.extend_from_slice(gap);
                line.extend_from_slice(chunk);
                gap = &[];
            }
        }
        out.push(line);
    }
    out
}

fn chunks(word: &[Ch], limit: usize) -> Vec<&[Ch]> {
    if width_of(word) <= limit {
        return vec![word];
    }
    let mut out = Vec::new();
    for part in word.split_inclusive(|c| matches!(c.g.as_str(), "," | "." | ";" | "-" | "+" | "|"))
    {
        let (mut start, mut w) = (0, 0);
        for (i, c) in part.iter().enumerate() {
            if w + c.w > limit && i > start {
                out.push(&part[start..i]);
                (start, w) = (i, 0);
            }
            w += c.w;
        }
        out.push(&part[start..]);
    }
    out
}

fn append_lines(buf: &mut Buf, lines: Vec<Buf>, prefix: &str, a: Attrs) {
    for l in lines {
        push(buf, prefix, a);
        buf.extend(l);
        buf.push(newline());
    }
}

fn line_blank(l: &[Ch]) -> bool {
    l.iter().all(|c| c.g.trim().is_empty())
}

fn trim_blank(lines: &mut Vec<Buf>) {
    while lines.last().is_some_and(|l| line_blank(l)) {
        lines.pop();
    }
    let lead = lines.iter().take_while(|l| line_blank(l)).count();
    lines.drain(..lead);
}

/// Styled string for one line; every style opens and closes within it.
fn paint(line: &[Ch], width: usize) -> String {
    let mut end = line.len();
    while end > 0 && is_space(&line[end - 1]) && line[end - 1].a.bg == Color::None {
        end -= 1;
    }
    let mut out = String::new();
    let mut run = String::new();
    let mut attrs = Attrs::default();
    for c in &line[..end] {
        if c.a != attrs && !run.is_empty() {
            attrs.painter().push(&mut out, &run);
            run.clear();
        }
        attrs = c.a;
        run.push_str(&c.g);
    }
    attrs.painter().push(&mut out, &run);
    // Deep nesting or a double-width character can still overrun a very narrow width.
    ansi::truncate(&out, width, "")
}

#[derive(Copy, Clone, PartialEq)]
enum Kind {
    Doc,
    Quote,
    List,
    Item,
}

/// One open container block.
struct Frame {
    kind: Kind,
    buf: Buf,
    avail: usize,
    /// Block children so far; the second and later ones get a separating line.
    blocks: usize,
    /// Next ordinal of an ordered list.
    number: Option<u64>,
    /// Buffer length before an item's bullet, so a checkbox can replace it.
    bullet_at: usize,
    last_was_list: bool,
}

impl Frame {
    fn new(kind: Kind, avail: usize) -> Frame {
        Frame {
            kind,
            buf: Vec::new(),
            avail: avail.max(1),
            blocks: 0,
            number: None,
            bullet_at: 0,
            last_was_list: false,
        }
    }
}

struct Table {
    aligns: Vec<Alignment>,
    head: Vec<Buf>,
    rows: Vec<Vec<Buf>>,
}

struct Renderer {
    stack: Vec<Frame>,
    /// Containers opened past `MAX_DEPTH`, which have no frame of their own.
    flattened: usize,
    /// Text of the open paragraph, heading or table cell.
    inline: Option<Buf>,
    styles: Vec<Attrs>,
    links: Vec<(String, usize)>,
    image: Option<(String, String)>,
    image_depth: usize,
    code: Option<(String, String)>,
    table: Option<Table>,
    /// Set by `<br>`, whose following space would otherwise indent the new line.
    after_br: bool,
    text: Attrs,
}

fn color(c: Color) -> Attrs {
    Attrs {
        fg: c,
        ..Attrs::default()
    }
}

fn pick(dark: u8, light: u8) -> Color {
    idx(if is_light() { light } else { dark })
}

fn render(body: &str, width: usize) -> Vec<String> {
    let body = sup_core::images::clean_body(body);
    if body.is_empty() || width == 0 {
        return Vec::new();
    }
    let text = color(pick(252, 234));
    let mut r = Renderer {
        stack: vec![Frame::new(Kind::Doc, width)],
        flattened: 0,
        inline: None,
        styles: vec![text],
        links: Vec::new(),
        image: None,
        image_depth: 0,
        code: None,
        table: None,
        after_br: false,
        text,
    };
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for event in TextMergeStream::new(Parser::new_ext(&body, options)) {
        r.event(event);
    }
    let doc = r.stack.swap_remove(0);
    let mut lines = wrap(&doc.buf, width);
    trim_blank(&mut lines);
    lines.iter().map(|l| paint(l, width)).collect()
}

impl Renderer {
    fn top(&mut self) -> &mut Frame {
        let last = self.stack.len() - 1;
        &mut self.stack[last]
    }

    fn style(&self) -> Attrs {
        self.styles.last().copied().unwrap_or(self.text)
    }

    fn target(&mut self) -> &mut Buf {
        match self.inline {
            Some(ref mut b) => b,
            None => {
                let last = self.stack.len() - 1;
                &mut self.stack[last].buf
            }
        }
    }

    fn put(&mut self, s: &str, a: Attrs) {
        push(self.target(), s, a);
    }

    /// Counts a block child and returns how many came before it.
    fn block(&mut self) -> usize {
        let top = self.top();
        top.blocks += 1;
        top.last_was_list = false;
        top.blocks - 1
    }

    fn open(&mut self, kind: Kind, avail: usize) -> bool {
        if self.stack.len() >= MAX_DEPTH {
            self.flattened += 1;
            return false;
        }
        self.stack.push(Frame::new(kind, avail));
        true
    }

    /// Pops a quote or list into its parent with `prefix` before every line.
    fn close(&mut self, prefix: &str) {
        if self.flattened > 0 {
            self.flattened -= 1;
            return;
        }
        let Some(frame) = self.stack.pop() else {
            return;
        };
        let mut lines = wrap(&frame.buf, frame.avail);
        if frame.kind == Kind::Quote {
            trim_blank(&mut lines);
        } else if lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        let text = self.text;
        append_lines(&mut self.top().buf, lines, prefix, text);
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => self.text_event(&t),
            Event::Code(t) => {
                if let Some((_, alt)) = &mut self.image {
                    alt.push_str(&t);
                    return;
                }
                let chip = Attrs {
                    fg: theme().text,
                    bg: theme().chip_bg,
                    ..self.style()
                };
                self.put(&format!(" {t} "), chip);
            }
            Event::SoftBreak => {
                // List items keep the author's line breaks, as glamour does.
                let keep = self.inline.is_none() && self.top().kind == Kind::Item;
                let a = self.style();
                self.put(if keep { "\n" } else { " " }, a);
            }
            Event::HardBreak => {
                let a = self.style();
                self.put("\n", a);
            }
            Event::Rule => {
                self.block();
                let a = color(pick(240, 249));
                push(&mut self.top().buf, "\n--------\n", a);
            }
            Event::InlineHtml(h) => {
                let tag = h.trim_start_matches('<').to_ascii_lowercase();
                if tag
                    .strip_prefix("br")
                    .is_some_and(|rest| rest.starts_with(['>', '/', ' ']))
                {
                    let a = self.style();
                    self.put("\n", a);
                    self.after_br = true;
                }
            }
            Event::TaskListMarker(done) => {
                let text = self.text;
                // A loose item opens a paragraph before the marker, but the bullet is in the frame.
                let flattened = self.flattened;
                let top = self.top();
                if top.kind == Kind::Item && flattened == 0 {
                    top.buf.truncate(top.bullet_at);
                    push(&mut top.buf, if done { "[✓] " } else { "[ ] " }, text);
                }
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => {
                if self.top().kind == Kind::Item {
                    // Glamour glues an item's paragraphs together; start each on its own line.
                    if self.block() > 0 {
                        let top = self.top();
                        if !top.buf.last().is_some_and(is_newline) {
                            top.buf.push(newline());
                        }
                    }
                } else {
                    if self.block() > 0 {
                        self.top().buf.push(newline());
                    }
                    self.inline = Some(Vec::new());
                }
            }
            Tag::Heading { .. } => {
                if self.block() > 0 {
                    self.top().buf.push(newline());
                }
                self.inline = Some(Vec::new());
                self.styles.push(Attrs {
                    fg: theme().text,
                    bold: true,
                    ..Attrs::default()
                });
            }
            Tag::BlockQuote(_) => {
                self.block();
                self.top().buf.push(newline());
                let avail = self.top().avail.saturating_sub(2);
                self.open(Kind::Quote, avail);
            }
            Tag::List(number) => {
                self.block();
                let top = self.top();
                top.last_was_list = true;
                top.buf.push(newline());
                let indent = if self.stack.iter().any(|f| f.kind == Kind::List) {
                    2
                } else {
                    0
                };
                let avail = self.top().avail.saturating_sub(indent);
                if self.open(Kind::List, avail) {
                    self.top().number = number;
                }
            }
            Tag::Item => {
                if self.flattened > 0 {
                    self.flattened += 1;
                    self.top().buf.push(newline());
                    return;
                }
                let text = self.text;
                let list = self.top();
                // Set by the previous item: a nested list already ended its own line.
                if list.blocks > 0 && !list.last_was_list {
                    list.buf.push(newline());
                }
                list.blocks += 1;
                let bullet = match &mut list.number {
                    Some(n) => {
                        *n += 1;
                        format!("{}. ", *n - 1)
                    }
                    None => "• ".to_string(),
                };
                let avail = list.avail;
                if self.open(Kind::Item, avail) {
                    let top = self.top();
                    top.bullet_at = top.buf.len();
                    push(&mut top.buf, &bullet, text);
                }
            }
            Tag::CodeBlock(kind) => {
                let lang = match kind {
                    pulldown_cmark::CodeBlockKind::Fenced(info) => info
                        .split([' ', ',', '{'])
                        .next()
                        .unwrap_or("")
                        .to_ascii_lowercase(),
                    pulldown_cmark::CodeBlockKind::Indented => String::new(),
                };
                self.block();
                self.code = Some((lang, String::new()));
            }
            Tag::HtmlBlock => {
                self.block();
            }
            Tag::Table(aligns) => {
                self.block();
                self.table = Some(Table {
                    aligns,
                    head: Vec::new(),
                    rows: Vec::new(),
                });
            }
            Tag::TableRow => {
                if let Some(t) = &mut self.table {
                    t.rows.push(Vec::new());
                }
            }
            Tag::TableCell => self.inline = Some(Vec::new()),
            Tag::Emphasis => self.styles.push(Attrs {
                italic: true,
                ..self.style()
            }),
            Tag::Strong => self.styles.push(Attrs {
                bold: true,
                ..self.style()
            }),
            Tag::Strikethrough => self.styles.push(Attrs {
                strike: true,
                ..self.style()
            }),
            Tag::Link { dest_url, .. } => {
                let at = self.target().len();
                self.links.push((dest_url.to_string(), at));
                self.styles.push(Attrs {
                    fg: pick(35, 29),
                    bold: true,
                    ..self.style()
                });
            }
            Tag::Image { dest_url, .. } => {
                if self.image.is_none() {
                    self.image = Some((dest_url.to_string(), String::new()));
                } else {
                    self.image_depth += 1;
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.flush_inline(),
            TagEnd::Heading(_) => {
                self.styles.pop();
                self.flush_inline();
            }
            TagEnd::BlockQuote(_) => self.close("│ "),
            TagEnd::List(_) => {
                let nested = self.stack.iter().filter(|f| f.kind == Kind::List).count() > 1;
                self.close(if nested { "  " } else { "" });
                let top = self.top();
                top.last_was_list = true;
            }
            TagEnd::Item => {
                if self.flattened > 0 {
                    self.flattened -= 1;
                    return;
                }
                if let Some(item) = self.stack.pop() {
                    let list = self.top();
                    list.last_was_list = item.last_was_list;
                    list.buf.extend(item.buf);
                }
            }
            TagEnd::CodeBlock => {
                if let Some((lang, code)) = self.code.take() {
                    self.code_block(&lang, &code);
                }
            }
            TagEnd::TableCell => {
                let cell = self.inline.take().unwrap_or_default();
                if let Some(t) = &mut self.table {
                    match t.rows.last_mut() {
                        Some(row) => row.push(cell),
                        None => t.head.push(cell),
                    }
                }
            }
            TagEnd::Table => {
                if let Some(t) = self.table.take() {
                    let text = self.text;
                    let top = self.top();
                    top.buf.push(newline());
                    let lines = table_lines(&t, top.avail, text);
                    append_lines(&mut top.buf, lines, "", text);
                }
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.styles.pop();
            }
            TagEnd::Link => {
                self.styles.pop();
                self.end_link();
            }
            TagEnd::Image => {
                if self.image_depth > 0 {
                    self.image_depth -= 1;
                } else if let Some((url, alt)) = self.image.take() {
                    let base = self.style();
                    if !alt.is_empty() {
                        let a = Attrs {
                            fg: idx(243),
                            ..base
                        };
                        self.put(&format!("Image: {alt} →"), a);
                    }
                    if !url.is_empty() {
                        self.put(" ", self.text);
                        let a = Attrs {
                            fg: pick(212, 205),
                            underline: true,
                            ..base
                        };
                        self.put(&url, a);
                    }
                }
            }
            _ => {}
        }
    }

    fn flush_inline(&mut self) {
        // A tight item's text goes straight into its frame, so there is nothing to flush.
        let Some(content) = self.inline.take() else {
            return;
        };
        let top = self.top();
        // A bullet already on this line counts toward the width.
        let start = top.buf.iter().rposition(is_newline).map_or(0, |i| i + 1);
        let mut line = top.buf.split_off(start);
        line.extend(content);
        let lines = wrap(&line, top.avail);
        append_lines(&mut top.buf, lines, "", Attrs::default());
    }

    fn url_style(&self) -> Attrs {
        Attrs {
            fg: pick(30, 36),
            underline: true,
            bold: self.style().bold,
            ..Attrs::default()
        }
    }

    /// Appends ` url` after the link text, or nothing when the text already says it.
    fn end_link(&mut self) {
        let Some((url, at)) = self.links.pop() else {
            return;
        };
        if url.is_empty() || url.starts_with('#') {
            return;
        }
        let style = self.url_style();
        let text = self.text;
        let buf = self.target();
        let label: String = buf.get(at..).unwrap_or(&[]).iter().map(|c| &*c.g).collect();
        if label == url || url.strip_prefix("mailto:") == Some(&label) {
            buf[at..].iter_mut().for_each(|c| c.a = style);
        } else {
            push(buf, " ", text);
            push(buf, &url, style);
        }
    }

    fn text_event(&mut self, t: &str) {
        if let Some((_, code)) = &mut self.code {
            code.push_str(t);
            return;
        }
        if let Some((_, alt)) = &mut self.image {
            alt.push_str(t);
            return;
        }
        let t = if std::mem::take(&mut self.after_br) {
            t.trim_start()
        } else {
            t
        };
        let a = self.style();
        if !self.links.is_empty() {
            // Autolinks must keep their text as written to be recognized as such.
            let is_url = self.links.last().is_some_and(|(u, _)| u == t);
            let s = if is_url { t.to_string() } else { emojify(t) };
            self.put(&s, a);
            return;
        }
        let mut rest = t;
        while let Some((start, end)) = find_url(rest) {
            self.put(&emojify(&rest[..start]), a);
            let style = self.url_style();
            self.put(&rest[start..end], style);
            rest = &rest[end..];
        }
        self.put(&emojify(rest), a);
    }

    fn code_block(&mut self, lang: &str, code: &str) {
        let plain = color(rgb(if is_light() { 0x2a2a2a } else { 0xc4c4c4 }));
        let top = self.top();
        top.buf.push(newline());
        let limit = top.avail.saturating_sub(2).max(1);
        for line in highlighted(lang, code) {
            let mut buf = Vec::new();
            let text = line.text.as_str();
            let mut at = 0;
            for s in &line.spans {
                let (start, end) = (s.start as usize, s.end as usize);
                let (Some(gap), Some(token)) = (text.get(at..start), text.get(start..end)) else {
                    continue;
                };
                push(&mut buf, gap, plain);
                let [r, g, b, _] = s.rgba;
                let a = Attrs {
                    fg: Color::Rgb(r, g, b),
                    bold: s.bold(),
                    italic: s.italic(),
                    ..Attrs::default()
                };
                push(&mut buf, token, a);
                at = end;
            }
            push(&mut buf, text.get(at..).unwrap_or(""), plain);
            // Unlike glamour, continuation lines keep the block's indent.
            append_lines(&mut top.buf, hard_wrap(&buf, limit), "  ", plain);
        }
    }
}

/// Code wraps at spaces but keeps its own indentation and spacing.
fn hard_wrap(line: &[Ch], limit: usize) -> Vec<Buf> {
    let mut out = Vec::new();
    let mut rest = line;
    while width_of(rest) > limit {
        let mut w = 0;
        let fit = rest
            .iter()
            .take_while(|c| {
                w += c.w;
                w <= limit
            })
            .count()
            .max(1);
        let at_space = rest[..(fit + 1).min(rest.len())]
            .iter()
            .rposition(is_space)
            .filter(|&i| !line_blank(&rest[..i]));
        let (cut, skip) = match at_space {
            Some(i) => (i, 1),
            None => (fit, 0),
        };
        out.push(rest[..cut].to_vec());
        rest = &rest[(cut + skip).min(rest.len())..];
    }
    if !rest.is_empty() || out.is_empty() {
        out.push(rest.to_vec());
    }
    out
}

/// The code's lines with syntax spans, via a synthetic diff of context lines.
fn highlighted(lang: &str, code: &str) -> Vec<DiffLine> {
    let lines: Vec<DiffLine> = code
        .strip_suffix('\n')
        .unwrap_or(code)
        .split('\n')
        .map(|l| DiffLine {
            kind: DiffLineKind::Context,
            old_no: 0,
            new_no: 0,
            text: l.replace('\t', "    ").into(),
            emph: Box::default(),
            spans: Box::default(),
        })
        .collect();
    let mut file = DiffFile {
        new_path: format!("x.{lang}"),
        hunks: vec![DiffHunk {
            old_start: 1,
            old_count: lines.len(),
            new_start: 1,
            new_count: lines.len(),
            header: String::new(),
            lines,
        }],
        ..DiffFile::default()
    };
    highlight_file(&mut file, theme().code);
    file.hunks.pop().map(|h| h.lines).unwrap_or_default()
}

/// Cuts a cell to `w` cells, ending in … when shortened.
fn clip_cell(cell: &[Ch], w: usize) -> Buf {
    if width_of(cell) <= w {
        return cell.to_vec();
    }
    let mut out = Vec::new();
    let mut used = 0;
    for c in cell {
        if used + c.w + 1 > w {
            break;
        }
        used += c.w;
        out.push(c.clone());
    }
    if w > 0 {
        let a = cell.first().map(|c| c.a).unwrap_or_default();
        push(&mut out, "…", a);
    }
    out
}

/// Column widths the way lipgloss sizes them: spread spare room evenly, shrink the padded columns first.
fn column_widths(t: &Table, cols: usize, width: usize) -> Vec<usize> {
    let cell_w = |row: &[Buf], i: usize| row.get(i).map_or(0, |c| width_of(c));
    let mut widths: Vec<usize> = (0..cols)
        .map(|i| {
            t.rows
                .iter()
                .map(|r| cell_w(r, i))
                .fold(cell_w(&t.head, i), usize::max)
        })
        .collect();
    // Separators between columns take one cell each.
    let room = width.saturating_sub(cols - 1);
    let mut total: usize = widths.iter().sum();
    if total < room {
        for i in (0..cols).cycle().take(room - total) {
            widths[i] += 1;
        }
        return widths;
    }
    let mut spare: Vec<usize> = (0..cols)
        .map(|i| {
            let mut w: Vec<usize> = t.rows.iter().map(|r| cell_w(r, i) + 1).collect();
            w.sort_unstable();
            let median = match w.len() {
                0 => 0,
                n if n % 2 == 0 => (w[n / 2 - 1] + w[n / 2]) / 2,
                n => w[n / 2],
            };
            widths[i].saturating_sub(median)
        })
        .collect();
    let largest = |v: &[usize]| (0..v.len()).rev().max_by_key(|&i| v[i]).unwrap_or(0);
    while total > room {
        let i = largest(&spare);
        if spare[i] == 0 {
            break;
        }
        let shrink = spare[i].min(total - room);
        widths[i] -= shrink;
        total -= shrink;
        spare[i] = 0;
    }
    while total > room {
        let i = largest(&widths);
        if widths[i] == 0 {
            break;
        }
        widths[i] -= 1;
        total -= 1;
    }
    widths
}

fn table_lines(t: &Table, width: usize, text: Attrs) -> Vec<Buf> {
    // Columns past the width can't show, and sizing thousands of them is quadratic.
    let cols = t.aligns.len().min(width);
    if cols == 0 {
        return Vec::new();
    }
    let widths = column_widths(t, cols, width);
    let row_line = |row: &[Buf], head: bool| {
        let mut line = Vec::new();
        for (i, &w) in widths.iter().enumerate() {
            if i > 0 {
                push(&mut line, "│", text);
            }
            let mut cell = clip_cell(row.get(i).map_or(&[][..], Vec::as_slice), w);
            if head {
                cell.iter_mut().for_each(|c| c.a.bold = true);
            }
            let spare = w.saturating_sub(width_of(&cell));
            let left = match t.aligns[i] {
                Alignment::Right => spare,
                Alignment::Center => spare / 2,
                _ => 0,
            };
            push(&mut line, &ansi::spaces(left), text);
            line.extend(cell);
            push(&mut line, &ansi::spaces(spare - left), text);
        }
        line
    };
    let mut rule = Vec::new();
    for (i, &w) in widths.iter().enumerate() {
        if i > 0 {
            push(&mut rule, "┼", text);
        }
        push(&mut rule, &"─".repeat(w), text);
    }
    let mut out = vec![row_line(&t.head, true), rule];
    out.extend(t.rows.iter().map(|r| row_line(r, false)));
    out
}

/// The next bare URL in `s`, with trailing punctuation left out, as GFM autolinks it.
fn find_url(s: &str) -> Option<(usize, usize)> {
    for (start, _) in s.match_indices(['h', 'w']) {
        let Some(prefix) = ["http://", "https://", "www."]
            .iter()
            .find(|p| s[start..].starts_with(**p))
        else {
            continue;
        };
        let boundary = s[..start]
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace() || "*_~(".contains(c));
        if !boundary {
            continue;
        }
        let mut end = s[start..]
            .find(|c: char| c.is_whitespace() || c == '<')
            .map_or(s.len(), |i| start + i);
        // A closing paren belongs to the URL only if the URL opened it.
        let count = |p| s[start..end].matches(p).count();
        let mut unopened = count(')').saturating_sub(count('('));
        while let Some(last) = s[start..end].chars().next_back() {
            if last == ')' && unopened > 0 {
                unopened -= 1;
            } else if !"?!.,:;*_~'\"".contains(last) {
                break;
            }
            end -= last.len_utf8();
        }
        if end > start + prefix.len() {
            return Some((start, end));
        }
    }
    None
}

/// Replaces known `:shortcode:`s; unknown ones stay as written.
fn emojify(s: &str) -> String {
    if !s.contains(':') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(':') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let hit = rest[1..].find(':').and_then(|n| {
            let name = &rest[1..1 + n];
            EMOJI
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v, n + 2))
        });
        match hit {
            Some((emoji, len)) => {
                out.push_str(emoji);
                rest = &rest[len..];
            }
            None => {
                out.push(':');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[rustfmt::skip]
const EMOJI: &[(&str, &str)] = &[
    ("+1", "👍"), ("-1", "👎"), ("100", "💯"), ("thumbsup", "👍"), ("thumbsdown", "👎"),
    ("smile", "😄"), ("smiley", "😃"), ("grinning", "😀"), ("grin", "😁"), ("laughing", "😆"),
    ("satisfied", "😆"), ("sweat_smile", "😅"), ("joy", "😂"), ("rofl", "🤣"), ("blush", "😊"),
    ("slightly_smiling_face", "🙂"), ("upside_down_face", "🙃"), ("wink", "😉"), ("relieved", "😌"),
    ("heart_eyes", "😍"), ("kissing_heart", "😘"), ("yum", "😋"), ("stuck_out_tongue", "😛"),
    ("sunglasses", "😎"), ("nerd_face", "🤓"), ("thinking", "🤔"), ("neutral_face", "😐"),
    ("expressionless", "😑"), ("smirk", "😏"), ("unamused", "😒"), ("roll_eyes", "🙄"),
    ("grimacing", "😬"), ("pensive", "😔"), ("confused", "😕"), ("worried", "😟"),
    ("open_mouth", "😮"), ("astonished", "😲"), ("flushed", "😳"), ("cry", "😢"), ("sob", "😭"),
    ("scream", "😱"), ("sweat", "😓"), ("tired_face", "😫"), ("sleeping", "😴"), ("angry", "😠"),
    ("rage", "😡"), ("exploding_head", "🤯"), ("partying_face", "🥳"), ("pleading_face", "🥺"),
    ("facepalm", "🤦"), ("shrug", "🤷"), ("skull", "💀"), ("ghost", "👻"), ("robot", "🤖"),
    ("poop", "💩"), ("hankey", "💩"), ("see_no_evil", "🙈"), ("eyes", "👀"), ("brain", "🧠"),
    ("wave", "👋"), ("ok_hand", "👌"), ("v", "✌️"), ("crossed_fingers", "🤞"), ("point_up", "☝️"),
    ("point_down", "👇"), ("point_left", "👈"), ("point_right", "👉"), ("raised_hand", "✋"),
    ("raised_hands", "🙌"), ("clap", "👏"), ("pray", "🙏"), ("handshake", "🤝"), ("muscle", "💪"),
    ("writing_hand", "✍️"), ("heart", "❤️"), ("broken_heart", "💔"), ("blue_heart", "💙"),
    ("green_heart", "💚"), ("yellow_heart", "💛"), ("purple_heart", "💜"), ("sparkling_heart", "💖"),
    ("fire", "🔥"), ("sparkles", "✨"), ("star", "⭐"), ("star2", "🌟"), ("zap", "⚡"),
    ("boom", "💥"), ("collision", "💥"), ("dizzy", "💫"), ("rocket", "🚀"), ("tada", "🎉"),
    ("confetti_ball", "🎊"), ("balloon", "🎈"), ("gift", "🎁"), ("trophy", "🏆"),
    ("medal_sports", "🏅"), ("dart", "🎯"), ("art", "🎨"), ("warning", "⚠️"), ("x", "❌"),
    ("heavy_check_mark", "✔️"), ("white_check_mark", "✅"), ("ballot_box_with_check", "☑️"),
    ("negative_squared_cross_mark", "❎"), ("question", "❓"), ("grey_question", "❔"),
    ("exclamation", "❗"), ("heavy_exclamation_mark", "❗"), ("bangbang", "‼️"),
    ("interrobang", "⁉️"), ("no_entry", "⛔"), ("no_entry_sign", "🚫"), ("stop_sign", "🛑"),
    ("construction", "🚧"), ("rotating_light", "🚨"), ("information_source", "ℹ️"),
    ("bulb", "💡"), ("memo", "📝"), ("pencil", "📝"), ("pencil2", "✏️"), ("book", "📖"),
    ("books", "📚"), ("bookmark", "🔖"), ("label", "🏷️"), ("clipboard", "📋"), ("pushpin", "📌"),
    ("round_pushpin", "📍"), ("paperclip", "📎"), ("link", "🔗"), ("scissors", "✂️"),
    ("lock", "🔒"), ("unlock", "🔓"), ("key", "🔑"), ("shield", "🛡️"), ("bug", "🐛"),
    ("beetle", "🐞"), ("ant", "🐜"), ("snail", "🐌"), ("turtle", "🐢"), ("rabbit", "🐰"),
    ("penguin", "🐧"), ("whale", "🐳"), ("crab", "🦀"), ("snake", "🐍"), ("unicorn", "🦄"),
    ("wrench", "🔧"), ("hammer", "🔨"), ("hammer_and_wrench", "🛠️"), ("nut_and_bolt", "🔩"),
    ("gear", "⚙️"), ("toolbox", "🧰"), ("mag", "🔍"), ("mag_right", "🔎"), ("microscope", "🔬"),
    ("test_tube", "🧪"), ("package", "📦"), ("truck", "🚚"), ("ship", "🚢"), ("airplane", "✈️"),
    ("computer", "💻"), ("iphone", "📱"), ("keyboard", "⌨️"), ("desktop_computer", "🖥️"),
    ("floppy_disk", "💾"), ("cd", "💿"), ("battery", "🔋"), ("electric_plug", "🔌"),
    ("satellite", "📡"), ("globe_with_meridians", "🌐"), ("earth_americas", "🌎"),
    ("camera", "📷"), ("video_camera", "📹"), ("movie_camera", "🎥"), ("microphone", "🎤"),
    ("headphones", "🎧"), ("speaker", "🔈"), ("loud_sound", "🔊"), ("mute", "🔇"), ("bell", "🔔"),
    ("no_bell", "🔕"), ("loudspeaker", "📢"), ("mega", "📣"), ("speech_balloon", "💬"),
    ("thought_balloon", "💭"), ("email", "📧"), ("envelope", "✉️"), ("inbox_tray", "📥"),
    ("outbox_tray", "📤"), ("calendar", "📆"), ("date", "📅"), ("clock1", "🕐"),
    ("hourglass", "⌛"), ("hourglass_flowing_sand", "⏳"), ("stopwatch", "⏱️"),
    ("alarm_clock", "⏰"), ("chart_with_upwards_trend", "📈"), ("chart_with_downwards_trend", "📉"),
    ("bar_chart", "📊"), ("moneybag", "💰"), ("dollar", "💵"), ("credit_card", "💳"),
    ("gem", "💎"), ("recycle", "♻️"), ("wastebasket", "🗑️"), ("fire_engine", "🚒"),
    ("ambulance", "🚑"), ("seedling", "🌱"), ("four_leaf_clover", "🍀"), ("rainbow", "🌈"),
    ("sunny", "☀️"), ("cloud", "☁️"), ("snowflake", "❄️"), ("ocean", "🌊"), ("coffee", "☕"),
    ("beer", "🍺"), ("beers", "🍻"), ("pizza", "🍕"), ("cake", "🍰"), ("cookie", "🍪"),
    ("arrow_up", "⬆️"), ("arrow_down", "⬇️"), ("arrow_left", "⬅️"), ("arrow_right", "➡️"),
    ("arrows_counterclockwise", "🔄"), ("rewind", "⏪"), ("fast_forward", "⏩"),
    ("red_circle", "🔴"), ("orange_circle", "🟠"), ("yellow_circle", "🟡"),
    ("green_circle", "🟢"), ("large_blue_circle", "🔵"), ("white_circle", "⚪"),
    ("black_circle", "⚫"), ("heavy_plus_sign", "➕"), ("heavy_minus_sign", "➖"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(body: &str, width: usize) -> Vec<String> {
        markdown_lines(body, width)
            .iter()
            .map(|l| ansi::strip(l).trim_end().to_string())
            .collect()
    }

    #[test]
    fn blocks_are_separated_like_glamour() {
        assert_eq!(
            plain(
                "# Title\n\nBody\nsame line.\n## Sub\n- a\n- b\n\n---\n> q",
                40
            ),
            [
                "Title",
                "",
                "Body same line.",
                "",
                "Sub",
                "",
                "• a",
                "• b",
                "",
                "--------",
                "",
                "│ q"
            ]
        );
    }

    #[test]
    fn lists_number_nest_and_tick() {
        assert_eq!(
            plain("7. a\n8. b\n   - c\n     - d\n9. e", 40),
            ["7. a", "8. b", "  • c", "    • d", "9. e"]
        );
        assert_eq!(
            plain("- [ ] open\n- [x] done", 40),
            ["[ ] open", "[✓] done"]
        );
        assert_eq!(
            plain("- [x] loose\n\n- two\n\n  more", 40),
            ["[✓] loose", "• two", "more"]
        );
    }

    #[test]
    fn text_sharing_a_bullet_line_is_not_cut() {
        assert_eq!(plain("- # one two", 8), ["• one", "two"]);
    }

    #[test]
    fn bare_urls_drop_trailing_punctuation() {
        let s = "awww.no (see https://a.io/x_(y)).";
        let (start, end) = find_url(s).unwrap();
        assert_eq!(&s[start..end], "https://a.io/x_(y)");
    }

    #[test]
    fn links_and_images_show_their_url_once() {
        assert_eq!(
            plain("[docs](http://a.io/x) <http://b.io> www.c.io.", 80),
            ["docs http://a.io/x http://b.io www.c.io."]
        );
        assert_eq!(
            plain("![alt](demo:x) [top](#t)", 80),
            ["Image: alt → demo:x top"]
        );
    }

    #[test]
    fn code_is_indented_wrapped_and_highlighted() {
        let lines = markdown_lines("```rust\nfn main() {}\n```", 40);
        assert_eq!(ansi::strip(&lines[0]), "  fn main() {}");
        assert!(lines[0].matches("\x1b[").count() > 2, "{:?}", lines[0]);
        assert_eq!(
            plain("```\n    alpha beta gamma\n```", 16),
            ["      alpha beta", "  gamma"]
        );
    }

    #[test]
    fn inline_code_is_a_padded_chip() {
        assert_eq!(plain("a `b` c", 40), ["a  b  c"]);
    }

    #[test]
    fn tables_fill_the_width() {
        assert_eq!(
            plain("| a | b |\n|---|--:|\n| 1 | 2 |", 11),
            ["a    │    b", "─────┼─────", "1    │    2"]
        );
    }

    #[test]
    fn html_is_dropped_but_br_breaks() {
        assert_eq!(plain("<div>x</div>\n\na <b>b</b><br> c", 40), ["a b", "c"]);
    }

    #[test]
    fn known_shortcodes_become_emoji() {
        assert_eq!(
            plain(":rocket: :nope: 10:30 `:tada:`", 40),
            ["🚀 :nope: 10:30  :tada:"]
        );
    }

    const CORPUS: &str = "# A heading that is rather long for a narrow view\n\n\
        Text with **bold**, _emph_, ~~gone~~, `some long inline code span` and \
        https://example.com/a/very/long/path/without/any/spaces/at/all.\n\n\
        > > nested quote with supercalifragilisticexpialidocious words\n\n\
        - item\n  - nested 日本語のテキストは幅が広い\n\n\
        | one | two | three | four |\n|-|-|-|-|\n| aaaaaaaaaaaa | 🚀🚀🚀 | c | d |\n\n\
        ```go\n\tfmt.Println(\"a very long string literal that goes on\")\n```";

    #[test]
    fn no_line_exceeds_the_width() {
        let deep = "> ".repeat(500) + "- x\n" + &"  - y\n".repeat(50);
        for body in [CORPUS, &deep] {
            for width in 1..90 {
                for line in markdown_lines(body, width).iter() {
                    assert!(ansi::width(line) <= width, "{width}: {line:?}");
                }
            }
        }
        assert!(plain("", 40).is_empty());
        assert!(plain(CORPUS, 0).is_empty());
    }

    #[test]
    fn every_line_closes_its_styles() {
        for line in markdown_lines(CORPUS, 24).iter() {
            let opens = line.matches("\x1b[").count() - line.matches("\x1b[0m").count();
            assert_eq!(opens, line.matches("\x1b[0m").count(), "{line:?}");
        }
    }

    #[test]
    fn decoded_control_characters_never_reach_the_output() {
        let body = "a &#27;[31m &#x1b;]0;t&#7; &#x9b;31m\u{1b}[2J\n\n`&#27;` [l](http://x/&#27;) \
            ![&#x1b;](u&#x9b;)\n\n| &#27; |\n|-|\n| &#x9b; |\n\n```\n\u{1b}\u{9b}\r\n```";
        for line in markdown_lines(body, 60).iter() {
            assert!(!ansi::strip(line).chars().any(char::is_control), "{line:?}");
            // Every escape left is one of our own SGR sequences.
            for seq in line.split('\x1b').skip(1) {
                let params: String = seq.chars().skip(1).take_while(|&c| c != 'm').collect();
                assert!(
                    seq.starts_with('[') && params.chars().all(|c| c.is_ascii_digit() || c == ';'),
                    "{line:?}"
                );
            }
        }
    }

    #[test]
    #[ignore = "dumps the comparison corpus for diffing against glamour"]
    fn dump_corpus() {
        let json = std::fs::read_to_string("/tmp/sup-rust-tui/mdcmp/corpus.json").unwrap();
        let cases: Vec<String> = serde_json::from_str(&json).unwrap();
        let mut out = String::new();
        for (i, c) in cases.iter().enumerate() {
            for w in [40, 76, 100] {
                out += &format!("=== case {i} w {w}\n");
                for l in plain(c, w) {
                    out += &l;
                    out.push('\n');
                }
            }
        }
        std::fs::write("/tmp/sup-rust-tui/mdcmp/rust.txt", out).unwrap();
    }
}
