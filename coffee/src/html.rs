//! GitHub's own HTML for a body, laid out as github.com does. The sizes are github-markdown-css's at
//! the 14 px a comment has there; the colours are the theme's.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use coffee::Color;
use sup_core::highlight::Palette;

use crate::app::{Act, SupApp, theme};
use crate::conversation::card;
use crate::images::{ImageJob, ImageState, is_inline_badge_image};
use crate::piece::{Look, Piece, Prim, mono, ui};
use crate::richtext::{Run, Style, advance};
use crate::theme::mix;

const SIZE: f32 = 14.0;
const GAP: f32 = 16.0;

// ---- The tree ----

#[derive(Debug)]
pub enum Node {
    Text(String),
    El(El),
}

#[derive(Debug, Default)]
pub struct El {
    /// Its place in the document, which names it between layouts.
    id: usize,
    tag: String,
    attrs: Vec<(String, String)>,
    kids: Vec<Node>,
}

impl El {
    fn attr(&self, name: &str) -> Option<&str> {
        let a = self.attrs.iter().find(|(k, _)| k == name)?;
        Some(a.1.as_str())
    }

    fn class(&self, name: &str) -> bool {
        self.attr("class")
            .is_some_and(|c| c.split_ascii_whitespace().any(|c| c == name))
    }

    fn els(&self) -> impl Iterator<Item = &El> {
        self.kids.iter().filter_map(|n| match n {
            Node::El(e) => Some(e),
            Node::Text(_) => None,
        })
    }

    /// The first element under this one that `f` picks.
    fn find<'a>(&'a self, f: &dyn Fn(&El) -> bool) -> Option<&'a El> {
        self.els()
            .find_map(|e| if f(e) { Some(e) } else { e.find(f) })
    }

    fn all<'a>(&'a self, tag: &str, out: &mut Vec<&'a El>) {
        for e in self.els() {
            if e.tag == tag {
                out.push(e);
            } else {
                e.all(tag, out);
            }
        }
    }

    fn text(&self, out: &mut String) {
        for n in &self.kids {
            match n {
                Node::Text(s) => out.push_str(s),
                Node::El(e) => e.text(out),
            }
        }
    }

    fn hidden(&self) -> bool {
        self.attr("hidden").is_some()
            || self.class("sr-only")
            || matches!(self.tag.as_str(), "script" | "style" | "template" | "rp")
    }
}

fn decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        let named = end.and_then(|end| {
            let c = match &rest[1..end] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => '\u{a0}',
                n => {
                    let n = n.strip_prefix('#')?;
                    let code = match n.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16),
                        None => n.parse(),
                    };
                    char::from_u32(code.ok()?)?
                }
            };
            Some((c, end + 1))
        });
        let (c, len) = named.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[len..];
    }
    out.push_str(rest);
    out
}

fn attrs(mut s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    loop {
        s = s.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        let end = s
            .find(|c: char| c.is_ascii_whitespace() || matches!(c, '=' | '/'))
            .unwrap_or(s.len());
        if end == 0 {
            return out;
        }
        let name = s[..end].to_ascii_lowercase();
        s = s[end..].trim_start();
        let mut value = "";
        if let Some(rest) = s.strip_prefix('=') {
            let rest = rest.trim_start();
            let (v, after) = match rest.chars().next() {
                Some(q @ ('"' | '\'')) => rest[1..].split_once(q).unwrap_or((&rest[1..], "")),
                _ => rest.split_at(
                    rest.find(|c: char| c.is_ascii_whitespace())
                        .unwrap_or(rest.len()),
                ),
            };
            (value, s) = (v, after);
        }
        out.push((name, decode(value)));
    }
}

/// The end of the tag that starts `s`: the first `>` outside quotes.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, b) in s.bytes().enumerate() {
        match (quote, b) {
            (Some(q), b) if q == b => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'>') => return Some(i),
            _ => {}
        }
    }
    None
}

pub fn parse(html: &str) -> Vec<Node> {
    const VOID: &[&str] = &["img", "br", "hr", "input", "source", "wbr", "col", "meta"];
    let mut open = vec![El::default()];
    let mut ids = 0;
    let mut rest = html;
    let close = |open: &mut Vec<El>| {
        let done = open.pop().expect("the root stays");
        open.last_mut()
            .expect("the root stays")
            .kids
            .push(Node::El(done));
    };
    while !rest.is_empty() {
        let at = rest.find('<').unwrap_or(rest.len());
        if at > 0 {
            let text = Node::Text(decode(&rest[..at]));
            open.last_mut().expect("the root stays").kids.push(text);
            rest = &rest[at..];
            continue;
        }
        if let Some(c) = rest.strip_prefix("<!--") {
            rest = c.split_once("-->").map_or("", |(_, after)| after);
            continue;
        }
        let Some(end) = tag_end(rest) else { break };
        let body = &rest[1..end];
        rest = &rest[end + 1..];
        if let Some(name) = body.strip_prefix('/') {
            let name = name.trim().to_ascii_lowercase();
            if let Some(i) = open.iter().rposition(|e| e.tag == name).filter(|i| *i > 0) {
                while open.len() > i {
                    close(&mut open);
                }
            }
            continue;
        }
        let split = body
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(body.len());
        ids += 1;
        let el = El {
            id: ids,
            tag: body[..split].to_ascii_lowercase(),
            attrs: attrs(&body[split..]),
            kids: Vec::new(),
        };
        let void = body.ends_with('/') || VOID.contains(&el.tag.as_str());
        open.push(el);
        // Nothing a hostile body nests deeper than this is worth a stack overflow.
        if void || open.len() > 200 {
            close(&mut open);
        }
    }
    while open.len() > 1 {
        close(&mut open);
    }
    open.pop().expect("the root stays").kids
}

pub struct Doc {
    key: u64,
    root: El,
}

/// `html` parsed, or `text` when GitHub's HTML for it isn't here.
pub fn doc(text: &str, html: &str) -> Rc<Doc> {
    thread_local! {
        static DOCS: RefCell<HashMap<u64, Rc<Doc>>> = RefCell::new(HashMap::new());
    }
    let mut h = DefaultHasher::new();
    (text, html).hash(&mut h);
    let key = h.finish();
    if let Some(d) = DOCS.with_borrow(|c| c.get(&key).cloned()) {
        return d;
    }
    let kids = if html.is_empty() {
        let plain = |p: &str| {
            let mut kids = Vec::new();
            for l in p.lines() {
                kids.push(Node::Text(l.to_string()));
                kids.push(Node::El(El {
                    tag: "br".into(),
                    ..El::default()
                }));
            }
            kids.pop();
            Node::El(El {
                tag: "p".into(),
                kids,
                ..El::default()
            })
        };
        let text = crate::images::clean_body(text);
        text.split("\n\n")
            .filter(|p| !p.trim().is_empty())
            .map(plain)
            .collect()
    } else {
        parse(html)
    };
    let root = El {
        kids,
        ..El::default()
    };
    let d = Rc::new(Doc { key, root });
    DOCS.with_borrow_mut(|c| {
        if c.len() >= 400 {
            c.clear();
        }
        c.insert(key, d.clone());
    });
    d
}

impl Doc {
    pub fn is_empty(&self) -> bool {
        let mut s = String::new();
        self.root.text(&mut s);
        s.trim().is_empty() && self.root.find(&|e| e.tag == "img").is_none()
    }

    pub fn images(&self, dark: bool) -> Vec<ImageJob> {
        fn walk(e: &El, dark: bool, out: &mut Vec<ImageJob>) {
            for e in e.els() {
                match e.tag.as_str() {
                    "picture" => out.extend(picture(e, dark).map(|(_, j)| j)),
                    "img" => out.extend(source(e, None)),
                    _ => walk(e, dark, out),
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, dark, &mut out);
        out
    }
}

/// What an `img` shows, named by what stays the same when GitHub signs its address again.
fn source(img: &El, from: Option<&El>) -> Option<ImageJob> {
    let url = match from {
        Some(s) => s.attr("srcset")?.split([',', ' ']).next()?,
        None => img.attr("src")?,
    };
    let at = from.unwrap_or(img);
    let key = match at.attr("data-canonical-src") {
        Some(k) => k,
        None if url.contains("private-user-images") => url.split('?').next()?,
        None => url,
    };
    (!url.is_empty()).then(|| ImageJob {
        key: key.to_string(),
        download_url: url.to_string(),
        alt: img.attr("alt").unwrap_or("").to_string(),
    })
}

fn picture(e: &El, dark: bool) -> Option<(&El, ImageJob)> {
    let img = e.find(&|e| e.tag == "img")?;
    let scheme = if dark { "dark" } else { "light" };
    let wanted = e.els().find(|s| {
        s.tag == "source"
            && s.attr("media").is_none_or(|m| {
                m.split_once("prefers-color-scheme")
                    .is_some_and(|(_, v)| v.trim_start_matches([':', ' ']).starts_with(scheme))
            })
    });
    let job = wanted
        .and_then(|s| source(img, Some(s)))
        .or_else(|| source(img, None))?;
    Some((img, job))
}

// ---- Lines ----

#[derive(Clone, Debug)]
struct Ink {
    style: Style,
    link: Option<Act>,
    /// How far the baseline is above the line's.
    up: f32,
    /// Its line height; none for `sub` and `sup`, which don't push lines apart.
    line: f32,
    strike: bool,
    under: bool,
    /// The box behind inline code, one number a box.
    chip: Option<usize>,
}

/// Where a font's baseline is under the middle of its line, for each point of size.
fn drop_of(s: &Style) -> f32 {
    if s.font == crate::fonts::code() {
        0.35
    } else {
        0.378
    }
}

impl Ink {
    fn new(style: Style) -> Self {
        Self {
            style,
            link: None,
            up: 0.0,
            line: style.size * 1.5,
            strike: false,
            under: false,
            chip: None,
        }
    }

    fn sized(&self, k: f32) -> Self {
        let mut i = self.clone();
        i.style.size *= k;
        i.line *= k;
        i
    }

    fn above(&self) -> f32 {
        self.line / 2.0 + drop_of(&self.style) * self.style.size + self.up
    }

    fn below(&self) -> f32 {
        self.line / 2.0 - drop_of(&self.style) * self.style.size - self.up
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Left,
    Center,
    Right,
}

impl Side {
    fn of(e: &El) -> Option<Self> {
        match e.attr("align")?.to_ascii_lowercase().as_str() {
            "left" => Some(Self::Left),
            "center" | "middle" => Some(Self::Center),
            "right" => Some(Self::Right),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
enum What {
    Text(String),
    /// A gap that ends a line rather than starting the next.
    Space(String),
    Break,
    Pad,
    Image {
        key: String,
        radius: f32,
    },
    Key(String),
    Glyph(String),
}

#[derive(Clone, Debug)]
struct Atom {
    what: What,
    ink: Rc<Ink>,
    w: f32,
    /// The size over and under the baseline of what isn't text.
    above: f32,
    below: f32,
    /// Whether a line may start here.
    free: bool,
    float: Option<Side>,
}

fn wide(c: char) -> bool {
    matches!(c as u32, 0x2e80..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff00..=0xff60 | 0x20000..=0x3ffff)
}

#[derive(Default)]
struct Atoms {
    list: Vec<Atom>,
    chips: usize,
}

impl Atoms {
    fn push(&mut self, what: What, ink: &Rc<Ink>, w: f32, above: f32, below: f32, free: bool) {
        self.list.push(Atom {
            what,
            ink: ink.clone(),
            w,
            above,
            below,
            free,
            float: None,
        });
    }

    fn after_space(&self) -> bool {
        self.list
            .last()
            .is_none_or(|a| matches!(a.what, What::Space(_) | What::Break))
    }

    fn brk(&mut self, ink: &Rc<Ink>) {
        self.push(What::Break, ink, 0.0, ink.above(), ink.below(), false);
    }

    fn word(&mut self, s: &str, ink: &Rc<Ink>, free: bool) {
        if !s.is_empty() {
            let w = advance(s, &ink.style);
            self.push(What::Text(s.into()), ink, w, ink.above(), ink.below(), free);
        }
    }

    fn text(&mut self, s: &str, ink: &Rc<Ink>) {
        let mut free = self.after_space()
            || matches!(self.list.last(), Some(a) if matches!(a.what, What::Image { .. }));
        let mut start = 0;
        let mut last: Option<char> = None;
        let mut it = s.char_indices().peekable();
        while let Some((i, c)) = it.next() {
            if matches!(c, ' ' | '\n' | '\t' | '\r') {
                self.word(&s[start..i], ink, free);
                start = i + c.len_utf8();
                // Code keeps its spaces, though not its line breaks.
                if ink.chip.is_some() || !self.after_space() {
                    let w = advance(" ", &ink.style);
                    self.push(
                        What::Space(" ".into()),
                        ink,
                        w,
                        ink.above(),
                        ink.below(),
                        false,
                    );
                }
                (free, last) = (true, None);
                continue;
            }
            let next = it.peek().map(|n| n.1);
            let hyphen = c == '-'
                && last.is_some_and(char::is_alphanumeric)
                && next.is_some_and(char::is_alphabetic);
            let cjk = next.is_some_and(|n| wide(c) && n.is_alphanumeric() || wide(n));
            if hyphen || cjk || c == '\u{200b}' {
                let end = i + c.len_utf8();
                self.word(&s[start..end], ink, free);
                (start, free) = (end, true);
            }
            last = Some(c);
        }
        self.word(&s[start..], ink, free);
    }
}

/// Part of a body beside a floated picture.
#[derive(Clone, Copy)]
struct Float {
    left: bool,
    w: f32,
    until: f32,
}

#[derive(Clone)]
struct Ctx {
    w: f32,
    ink: Rc<Ink>,
    side: Side,
    /// Finding the narrowest something can be, not laying it out.
    narrow: bool,
    /// Finding how wide something is: nothing is centred.
    measuring: bool,
    /// How far a list's items are set in.
    inset: f32,
    /// The lists it is in: `ul`s, `ol`s.
    lists: (u8, u8),
    float: Option<Float>,
}

#[derive(Default)]
struct Out {
    /// Margins, which overlap their neighbours'.
    top: f32,
    bottom: f32,
    pieces: Vec<Piece>,
    /// The first line's baseline, for a list's marker.
    base: Option<f32>,
    float: Option<(Float, Vec<Prim>)>,
}

impl Out {
    fn height(&self) -> f32 {
        self.pieces.iter().map(|p| p.h).sum()
    }
}

fn right_edge(pieces: &[Piece]) -> f32 {
    let mut m = 0.0f32;
    for p in pieces.iter().flat_map(|p| &p.prims) {
        m = m.max(match p {
            Prim::Text { x, run, .. } => x + run.w,
            Prim::Image { x, w, .. } | Prim::Glyph { x, w, .. } => x + w,
            Prim::Scroll { x, inner, .. } => x + right_edge(std::slice::from_ref(inner)),
            _ => 0.0,
        });
    }
    m
}

struct Lay<'a> {
    app: &'a SupApp,
    doc: u64,
    dark: bool,
}

fn heading(tag: &str) -> Option<(f32, bool)> {
    Some(match tag {
        "h1" => (2.0, true),
        "h2" => (1.5, true),
        "h3" => (1.25, false),
        "h4" => (1.0, false),
        "h5" => (0.875, false),
        "h6" => (0.85, false),
        _ => return None,
    })
}

fn is_block(e: &El) -> bool {
    match e.tag.as_str() {
        "p" | "div" | "ul" | "ol" | "li" | "blockquote" | "pre" | "table" | "details" | "hr"
        | "dl" | "dt" | "dd" | "section" | "center" | "figure" | "figcaption" | "video"
        | "article" | "header" | "footer" => true,
        t if heading(t).is_some() => true,
        "picture" | "svg" | "img" => false,
        _ => e.els().any(is_block),
    }
}

fn palette_color(c: [u8; 4]) -> Color {
    let [r, g, b, a] = c.map(|v| v as f32 / 255.0);
    Color { r, g, b, a }
}

/// The colours of one of GitHub's `pl-` code classes.
fn token(e: &El, dark: bool) -> (Option<Color>, Option<Color>) {
    let t = theme();
    let f = |v: f32| (v * 255.0).round() as u8;
    let p = Palette::soft(
        dark,
        [f(t.faint.r), f(t.faint.g), f(t.faint.b), f(t.faint.a)],
    );
    let mut fg = None;
    let mut bg = None;
    for c in e.attr("class").unwrap_or_default().split_ascii_whitespace() {
        fg = Some(palette_color(match c {
            "pl-c" => p.comment,
            "pl-k" => p.keyword,
            "pl-s" | "pl-pds" | "pl-sr" => p.string,
            "pl-en" | "pl-e" => p.function,
            "pl-c1" => p.constant,
            "pl-v" | "pl-smi" => p.property,
            "pl-ent" => p.tag,
            "pl-mi1" => {
                (fg, bg) = (Some(t.add_num), Some(t.add_bg));
                continue;
            }
            "pl-md" => {
                (fg, bg) = (Some(t.del_num), Some(t.del_bg));
                continue;
            }
            "pl-mh" | "pl-ms" => p.keyword,
            _ => continue,
        }));
    }
    (fg, bg)
}

type CodeRun = (String, Option<Color>, Option<Color>);

fn code_runs(
    nodes: &[Node],
    dark: bool,
    fg: Option<Color>,
    bg: Option<Color>,
    out: &mut Vec<CodeRun>,
) {
    for n in nodes {
        match n {
            Node::Text(s) => out.push((s.clone(), fg, bg)),
            Node::El(e) if e.tag == "br" => out.push(("\n".into(), fg, bg)),
            Node::El(e) => {
                let (f, b) = token(e, dark);
                code_runs(&e.kids, dark, f.or(fg), b.or(bg), out);
            }
        }
    }
}

/// One line of code, tabs opened out. Returns how far it reaches.
fn code_line(p: &mut Piece, runs: &[CodeRun], x: f32, line: f32, style: Style) -> f32 {
    let mut at = x;
    let mut col = 0;
    for (s, fg, bg) in runs {
        let mut text = String::new();
        for c in s.chars() {
            let n = if c == '\t' { 4 - col % 4 } else { 1 };
            col += n;
            if c == '\t' {
                text.extend(std::iter::repeat_n(' ', n));
            } else {
                text.push(c);
            }
        }
        if text.is_empty() {
            continue;
        }
        let w = advance(&text, &style);
        if let Some(bg) = bg {
            p.rect(at, 0.0, w, line, *bg);
        }
        if !text.trim().is_empty() {
            let style = Style {
                color: fg.unwrap_or(style.color),
                ..style
            };
            p.prims.push(Prim::Text {
                x: at,
                y: 0.0,
                line,
                run: Run {
                    x: 0.0,
                    w,
                    text,
                    style,
                    link: None,
                },
            });
        }
        at += w;
    }
    at
}

fn roman(mut n: usize) -> String {
    const R: [(usize, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut out = String::new();
    for (v, s) in R {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    out
}

fn letters(mut n: usize) -> String {
    let mut out = Vec::new();
    while n > 0 {
        out.push(b'a' + ((n - 1) % 26) as u8);
        n = (n - 1) / 26;
    }
    out.iter().rev().map(|b| *b as char).collect()
}

/// "2 hours ago", as github.com writes it.
fn ago(at: &str) -> Option<String> {
    let t = chrono::DateTime::parse_from_rfc3339(at).ok()?;
    let d = chrono::Utc::now().signed_duration_since(t);
    let n = |n: i64, one: &str, unit: &str| {
        if n == 1 {
            one.to_string()
        } else {
            format!("{n} {unit}s ago")
        }
    };
    Some(match (d.num_minutes(), d.num_hours(), d.num_days()) {
        (..=0, ..) => "now".into(),
        (m @ ..=59, ..) => n(m, "1 minute ago", "minute"),
        (_, h @ ..=23, _) => n(h, "1 hour ago", "hour"),
        (_, _, d @ ..=6) => n(d, "yesterday", "day"),
        (_, _, d @ ..=29) => n(d / 7, "last week", "week"),
        _ => {
            let t = t.with_timezone(&chrono::Local);
            let this_year =
                t.format("%Y").to_string() == chrono::Local::now().format("%Y").to_string();
            let f = if this_year {
                "on %b %-d"
            } else {
                "on %b %-d, %Y"
            };
            t.format(f).to_string()
        }
    })
}

impl Lay<'_> {
    /// How big an image is drawn, from its attributes and, once loaded, its own size.
    fn image_size(&self, img: &El, job: &ImageJob, max: f32) -> (f32, f32) {
        let len = |name: &str| {
            let v = img.attr(name)?.trim();
            match v.strip_suffix('%') {
                Some(p) if name == "width" => p.parse::<f32>().ok().map(|p| p / 100.0 * max),
                Some(_) => None,
                None => v.trim_end_matches("px").parse().ok(),
            }
        };
        let (w, h) = (
            len("width").filter(|v: &f32| *v > 0.0),
            len("height").filter(|v: &f32| *v > 0.0),
        );
        let (nw, nh) = match (self.app.images.get(&job.key), w, h) {
            (Some(ImageState::Ready(p)), ..) => (p.w, p.h),
            (_, Some(w), Some(h)) => (w, h),
            _ if job.key.ends_with(".svg") || is_inline_badge_image(&job.alt, &job.key) => {
                (90.0, 20.0)
            }
            _ => (360.0, 120.0),
        };
        let ratio = nw / nh;
        let (mut iw, mut ih) = match (w, h) {
            (Some(w), _) => (w, w / ratio),
            (None, Some(h)) => (h * ratio, h),
            _ => (nw, nh),
        };
        if iw > max {
            (iw, ih) = (max, max / ratio);
        }
        if let (Some(_), Some(h)) = (w, h) {
            ih = ih.min(h);
        }
        (iw.max(1.0), ih.max(1.0))
    }

    fn image(&self, img: &El, job: ImageJob, ink: &Rc<Ink>, c: &Ctx, out: &mut Atoms) {
        if let Some(ImageState::Failed(_)) = self.app.images.get(&job.key) {
            // A browser shows the words when the picture is gone.
            let said = if job.alt.is_empty() {
                "image"
            } else {
                &job.alt
            };
            return out.text(said, ink);
        }
        let (w, h) = self.image_size(img, &job, c.w);
        let align = img.attr("align").unwrap_or_default().to_ascii_lowercase();
        let size = c.ink.style.size;
        let (above, below) = match align.as_str() {
            "middle" => (h / 2.0, h / 2.0),
            "center" | "absmiddle" => (h / 2.0 + size * 0.26, h / 2.0 - size * 0.26),
            "top" | "texttop" => (size * 0.967, h - size * 0.967),
            _ => (h, 0.0),
        };
        let mut ink = Ink::clone(ink);
        // GitHub links every picture to itself; that is a click to look closer.
        if let Some(Act::Url(u)) = &ink.link
            && (*u == job.download_url || *u == job.key)
        {
            ink.link = None;
        }
        let round = img
            .attr("style")
            .is_some_and(|s| s.contains("border-radius"));
        let what = What::Image {
            key: job.key,
            radius: if round { 6.0 } else { 0.0 },
        };
        let up = ink.up;
        let w = if c.narrow { 0.0 } else { w };
        out.push(what, &Rc::new(ink), w, above + up, below - up, true);
        if let Some(a) = out.list.last_mut() {
            a.float = match align.as_str() {
                "left" => Some(Side::Left),
                "right" => Some(Side::Right),
                _ => None,
            };
        }
    }

    fn collect(&self, nodes: &[Node], ink: &Rc<Ink>, c: &Ctx, out: &mut Atoms) {
        let t = theme();
        for n in nodes {
            let e = match n {
                Node::Text(s) => {
                    out.text(s, ink);
                    continue;
                }
                Node::El(e) if e.hidden() => continue,
                Node::El(e) => e,
            };
            let mut new = Ink::clone(ink);
            match e.tag.as_str() {
                "br" => {
                    out.brk(ink);
                    continue;
                }
                "img" => {
                    if let Some(job) = source(e, None) {
                        self.image(e, job, ink, c, out);
                    }
                    continue;
                }
                "picture" => {
                    if let Some((img, job)) = picture(e, self.dark) {
                        self.image(img, job, ink, c, out);
                    }
                    continue;
                }
                "svg" => {
                    if e.class("octicon")
                        && let Some(d) = e.find(&|e| e.tag == "path").and_then(|p| p.attr("d"))
                    {
                        let what = What::Glyph(d.to_string());
                        out.push(what, ink, 16.0, 8.0 + 4.0, 8.0 - 4.0, true);
                        out.push(What::Pad, ink, 8.0, 0.0, 0.0, false);
                    }
                    continue;
                }
                "kbd" => {
                    let mut s = String::new();
                    e.text(&mut s);
                    let w = advance(&s, &mono(11.0, ink.style.color)) + 10.0;
                    out.push(What::Key(s), ink, w, 10.0 + 3.6, 10.0 - 3.6, true);
                    continue;
                }
                "input" => continue,
                "relative-time" | "time" => {
                    let said = e.attr("datetime").and_then(ago);
                    match said {
                        Some(s) => out.text(&s, ink),
                        None => self.collect(&e.kids, ink, c, out),
                    }
                    continue;
                }
                "a" => {
                    if let Some(u) = e
                        .attr("href")
                        .filter(|u| u.starts_with("http") || u.starts_with("mailto:"))
                    {
                        new.link = Some(Act::Url(u.to_string()));
                    }
                    if e.attr("href").is_some() {
                        new.style.color = t.accent;
                    }
                    if e.class("user-mention") || e.class("team-mention") {
                        new.style.weight = 600;
                        new.style.color = ink.style.color;
                    }
                }
                "strong" | "b" | "dt" | "th" => new.style.weight = 600,
                "em" | "i" | "dfn" | "cite" | "var" => new.style.italic = true,
                "del" | "s" | "strike" => new.strike = true,
                "ins" | "u" => new.under = true,
                "small" => new = ink.sized(0.9),
                "mark" => {
                    out.chips += 1;
                    new.chip = Some(out.chips);
                    new.style.bg = Some(t.amber_bg);
                }
                "sub" | "sup" => {
                    let size = ink.style.size * 0.75;
                    new.style.size = size;
                    new.line = 0.0;
                    new.up += size * if e.tag == "sup" { 0.5 } else { -0.25 };
                    if e.kids
                        .iter()
                        .any(|k| matches!(k, Node::El(a) if a.attr("data-footnote-ref").is_some()))
                    {
                        new.style.color = t.accent;
                        let ink = Rc::new(new.clone());
                        out.word("[", &ink, false);
                        self.collect(&e.kids, &ink, c, out);
                        out.word("]", &ink, false);
                        continue;
                    }
                }
                "code" | "tt" | "samp" => {
                    out.chips += 1;
                    let k = 0.85;
                    new = ink.sized(k);
                    new.style.font = crate::fonts::code();
                    new.style.bg = Some(t.muted.alpha(0.2));
                    new.chip = Some(out.chips);
                    let pad = new.style.size * 0.4;
                    let ink = Rc::new(new);
                    let free = out.after_space();
                    out.push(What::Pad, &ink, pad, ink.above(), ink.below(), free);
                    let from = out.list.len();
                    self.collect(&e.kids, &ink, c, out);
                    // The first word stays with the padding before it.
                    if let Some(a) = out.list.get_mut(from) {
                        a.free = false;
                    }
                    out.push(What::Pad, &ink, pad, ink.above(), ink.below(), false);
                    continue;
                }
                "math-renderer" => {
                    let mut s = String::new();
                    e.text(&mut s);
                    new.style.italic = true;
                    out.text(s.trim_matches('$'), &Rc::new(new));
                    continue;
                }
                tag => {
                    if let Some((k, _)) = heading(tag) {
                        new = ink.sized(k);
                        new.style.weight = 600;
                    } else if is_block(e) {
                        if !out.after_space() {
                            out.brk(ink);
                        }
                        self.collect(&e.kids, ink, c, out);
                        out.brk(ink);
                        continue;
                    }
                }
            }
            self.collect(&e.kids, &Rc::new(new), c, out);
        }
    }

    /// One line, its atoms placed on a shared baseline.
    fn line(&self, atoms: &[Atom], x: f32, w: f32, c: &Ctx) -> (Piece, f32) {
        let t = theme();
        let end = atoms
            .iter()
            .rposition(|a| !matches!(a.what, What::Space(_)) || a.ink.chip.is_some())
            .map_or(0, |i| i + 1);
        let atoms = &atoms[..end];
        let (mut above, mut below) = (c.ink.above(), c.ink.below());
        for a in atoms {
            above = above.max(a.above);
            below = below.max(a.below);
        }
        let used: f32 = atoms.iter().map(|a| a.w).sum();
        let mut at = x + match c.side {
            _ if c.measuring => 0.0,
            Side::Left => 0.0,
            Side::Center => ((w - used) / 2.0).max(0.0),
            Side::Right => (w - used).max(0.0),
        };
        let mut p = Piece::space((above + below).round());
        let mut i = 0;
        while i < atoms.len() {
            let a = &atoms[i];
            let ink = &a.ink;
            if i == 0 || atoms[i - 1].ink.chip != ink.chip {
                let boxed = ink.chip.and(ink.style.bg);
                if let Some(bg) = boxed {
                    let run = atoms[i..].iter().take_while(|b| b.ink.chip == ink.chip);
                    let bw: f32 = run.map(|b| b.w).sum();
                    let s = ink.style.size;
                    let top = above - ink.up - s * 1.15;
                    p.round(at, top, bw, s * 1.6, 6.0, bg, None);
                }
            }
            match &a.what {
                What::Text(_) | What::Space(_) => {
                    let mut text = String::new();
                    let mut n = i;
                    while n < atoms.len() && Rc::ptr_eq(&atoms[n].ink, ink) {
                        match &atoms[n].what {
                            What::Text(s) | What::Space(s) => text.push_str(s),
                            _ => break,
                        }
                        n += 1;
                    }
                    let w: f32 = atoms[i..n].iter().map(|a| a.w).sum();
                    let s = ink.style;
                    let line = (s.size * 1.5).ceil();
                    let y = above - ink.up - line / 2.0 - drop_of(&s) * s.size;
                    let mut flat = |up: f32| {
                        p.rect(at, above - ink.up - up, w, 1.0, s.color);
                    };
                    if ink.strike {
                        flat(s.size * 0.28);
                    }
                    if ink.under {
                        flat(-2.0);
                    }
                    if !text.trim().is_empty() {
                        let run = Run {
                            x: 0.0,
                            w,
                            text,
                            style: Style { bg: None, ..s },
                            link: ink.link.clone(),
                        };
                        p.prims.push(Prim::Text {
                            x: at,
                            y,
                            line,
                            run,
                        });
                    }
                    at += w;
                    i = n;
                    continue;
                }
                What::Image { key, radius } => p.prims.push(Prim::Image {
                    key: key.clone(),
                    x: at,
                    y: above - a.above,
                    w: a.w,
                    h: a.above + a.below,
                    radius: *radius,
                    link: ink.link.clone(),
                }),
                What::Glyph(d) => p.prims.push(Prim::Glyph {
                    path: d.clone(),
                    x: at,
                    y: above - a.above,
                    w: a.w,
                    color: ink.style.color,
                }),
                What::Key(s) => {
                    let y = above - a.above;
                    p.round(at, y, a.w, 20.0, 6.0, t.surface_alt, Some(t.border_strong));
                    let style = mono(11.0, t.text);
                    let run = Run {
                        x: 0.0,
                        w: a.w - 10.0,
                        text: s.clone(),
                        style,
                        link: None,
                    };
                    p.prims.push(Prim::Text {
                        x: at + 5.0,
                        y: y + 2.0,
                        line: 16.0,
                        run,
                    });
                }
                What::Pad | What::Break => {}
            }
            at += a.w;
            i += 1;
        }
        (p, above)
    }

    fn inline(&self, nodes: &[&Node], c: &Ctx) -> Out {
        let mut atoms = Atoms::default();
        for n in nodes {
            self.collect(std::slice::from_ref(*n), &c.ink, c, &mut atoms);
        }
        let mut list = atoms.list;
        let mut out = Out::default();
        let mut float = c.float;
        // Floats on one side stand beside each other, the first outermost.
        let side = list.iter().find_map(|a| a.float);
        if let (Some(side), None, false) = (side, float, c.measuring) {
            let left = side == Side::Left;
            let mut f = Float {
                left,
                w: 0.0,
                until: 0.0,
            };
            let mut prims = Vec::new();
            list.retain(|a| {
                let What::Image { key, radius } = &a.what else {
                    return true;
                };
                if a.float != Some(side) || (f.w > 0.0 && f.w + a.w > c.w) {
                    return true;
                }
                let (w, h) = (a.w, a.above + a.below);
                prims.push(Prim::Image {
                    key: key.clone(),
                    x: if left { f.w } else { c.w - f.w - w },
                    y: 0.0,
                    w,
                    h,
                    radius: *radius,
                    link: a.ink.link.clone(),
                });
                f.w += w + 20.0;
                f.until = f.until.max(h);
                false
            });
            float = Some(f);
            out.float = Some((f, prims));
        }
        // A `br` at the end ends the line it is on.
        while matches!(list.last(), Some(a) if matches!(a.what, What::Break | What::Space(_))) {
            list.pop();
        }
        if list.is_empty() {
            return out;
        }
        let mut y = 0.0;
        let mut start = 0;
        while start < list.len() {
            let (x, w) = match float {
                Some(f) if y < f.until => (if f.left { f.w } else { 0.0 }, c.w - f.w),
                _ => (0.0, c.w),
            };
            while matches!(list.get(start), Some(a) if matches!(a.what, What::Space(_)) && a.ink.chip.is_none())
            {
                start += 1;
            }
            let (mut end, mut used) = (start, 0.0);
            let mut cut = None;
            while end < list.len() {
                let a = &list[end];
                if matches!(a.what, What::Break) {
                    cut = Some(end + 1);
                    break;
                }
                // Everything up to the next place a line may start goes together.
                let n = 1 + list[end + 1..]
                    .iter()
                    .take_while(|a| !a.free && !matches!(a.what, What::Break | What::Space(_)))
                    .count();
                let word: f32 = list[end..end + n].iter().map(|a| a.w).sum();
                let space = matches!(a.what, What::Space(_));
                if !space && used + word > w + 0.01 {
                    if end > start {
                        break;
                    }
                    if !c.narrow && split(&mut list, end, end + n, w) {
                        used = 0.0;
                        end = start;
                        let fits = list[start..]
                            .iter()
                            .take_while(|a| {
                                used += a.w;
                                used <= w + 0.01
                            })
                            .count();
                        end += fits.max(1);
                        break;
                    }
                }
                used += word;
                end += n;
            }
            let (p, base) = self.line(&list[start..end], x, w, c);
            out.base.get_or_insert(base);
            y += p.h;
            out.pieces.push(p);
            start = cut.unwrap_or(end);
        }
        out
    }

    /// Children stacked, their margins overlapping.
    fn blocks(&self, kids: &[Node], c: &Ctx) -> Out {
        let mut out = Out::default();
        let mut run: Vec<&Node> = Vec::new();
        let mut beside: Option<(Float, usize, f32)> = None;
        let add =
            |o: Out, out: &mut Out, last: bool, at_float: &mut Option<(Float, usize, f32)>| {
                if !o.pieces.is_empty() || o.float.is_some() {
                    if out.pieces.is_empty() {
                        out.top = out.top.max(o.top);
                    } else {
                        out.pieces.push(Piece::space(out.bottom.max(o.top)));
                    }
                    let from = out.pieces.len();
                    if out.base.is_none() {
                        out.base = o.base;
                    }
                    out.bottom = o.bottom;
                    let y = out.height();
                    let mut o = o;
                    if let Some((f, prims)) = o.float.take() {
                        if o.pieces.is_empty() {
                            o.pieces.push(Piece::space(0.0));
                        }
                        o.pieces[0].prims.extend(prims);
                        *at_float = Some((f, from, y));
                    }
                    out.pieces.append(&mut o.pieces);
                } else {
                    out.bottom = out.bottom.max(o.top).max(o.bottom);
                }
                // A float and what is beside it scroll as one piece.
                if let Some((f, from, y)) = *at_float
                    && (last || out.height() >= y + f.until)
                {
                    let mut p = Piece::joined(out.pieces.split_off(from));
                    p.h = p.h.max(f.until);
                    out.pieces.push(p);
                    *at_float = None;
                }
            };
        let flush = |run: &mut Vec<&Node>, c: &Ctx| {
            let blank = run
                .iter()
                .all(|n| matches!(n, Node::Text(s) if s.trim_ascii().is_empty()));
            let nodes = std::mem::take(run);
            if blank {
                Out::default()
            } else {
                self.inline(&nodes, c)
            }
        };
        let here = |b: &Option<(Float, usize, f32)>, out: &Out| {
            b.map(|(f, _, y)| Float {
                until: f.until - (out.height() + out.bottom - y),
                ..f
            })
            .filter(|f| f.until > 0.0)
        };
        for n in kids {
            match n {
                Node::El(e) if e.hidden() => {}
                Node::El(e) if is_block(e) => {
                    if !run.is_empty() {
                        let c = Ctx {
                            float: here(&beside, &out),
                            ..c.clone()
                        };
                        let o = flush(&mut run, &c);
                        add(o, &mut out, false, &mut beside);
                    }
                    let float = here(&beside, &out);
                    let mut c = Ctx { float, ..c.clone() };
                    let mut dx = 0.0;
                    if let (Some(f), false) = (float, e.tag == "p") {
                        c.w -= f.w;
                        c.float = None;
                        dx = if f.left { f.w } else { 0.0 };
                    }
                    let mut o = self.block(e, &c);
                    o.pieces.iter_mut().for_each(|p| p.shift(dx, 0.0));
                    add(o, &mut out, false, &mut beside);
                }
                n => run.push(n),
            }
        }
        let c = Ctx {
            float: here(&beside, &out),
            ..c.clone()
        };
        let o = flush(&mut run, &c);
        add(o, &mut out, true, &mut beside);
        out
    }

    /// `kids` in a box of their own: no margin at either end.
    fn boxed(&self, kids: &[Node], c: &Ctx) -> Out {
        let mut o = self.blocks(kids, c);
        (o.top, o.bottom) = (0.0, 0.0);
        o
    }

    fn block(&self, e: &El, c: &Ctx) -> Out {
        let t = theme();
        let mut c = c.clone();
        if let Some(side) = Side::of(e) {
            c.side = side;
        }
        let em = c.ink.style.size;
        if let Some((k, ruled)) = heading(&e.tag) {
            let mut ink = c.ink.sized(k);
            ink.style.weight = 600;
            ink.style.color = if e.tag == "h6" {
                t.muted
            } else {
                t.text_bright
            };
            ink.line = ink.style.size * 1.25;
            let size = ink.style.size;
            c.ink = Rc::new(ink);
            let mut o = self.blocks(&e.kids, &c);
            if ruled && !o.pieces.is_empty() {
                let mut p = Piece::space((size * 0.3).round() + 1.0);
                p.rect(0.0, p.h - 1.0, c.w, 1.0, t.border);
                o.pieces.push(p);
            }
            (o.top, o.bottom) = (24.0, GAP);
            return o;
        }
        match e.tag.as_str() {
            "p" | "figure" => {
                if e.class("markdown-alert-title") {
                    let mut ink = Ink::clone(&c.ink);
                    ink.line = em;
                    c.ink = Rc::new(ink);
                }
                // Straight to its lines, so a float in it can reach past it.
                let mut o = if e.els().any(is_block) {
                    self.blocks(&e.kids, &c)
                } else {
                    self.inline(&e.kids.iter().collect::<Vec<_>>(), &c)
                };
                o.bottom = GAP;
                o
            }
            "center" => {
                c.side = Side::Center;
                self.blocks(&e.kids, &c)
            }
            "ul" | "ol" => self.list(e, &c),
            "hr" => {
                let mut p = Piece::space(4.0);
                p.rect(0.0, 0.0, c.w, 4.0, t.border);
                Out {
                    top: 24.0,
                    bottom: 24.0,
                    pieces: vec![p],
                    ..Out::default()
                }
            }
            "blockquote" => {
                let mut ink = Ink::clone(&c.ink);
                ink.style.color = t.muted;
                c.ink = Rc::new(ink);
                self.barred(&e.kids, &c, t.border_strong, 0.0)
            }
            "div" if e.class("markdown-alert") => {
                let kind = |k: &str| e.class(&format!("markdown-alert-{k}"));
                let color = match () {
                    () if kind("tip") => t.green_bright,
                    () if kind("important") => t.purple,
                    () if kind("warning") => t.amber,
                    () if kind("caution") => t.red_bright,
                    () => t.blue,
                };
                self.barred(&e.kids, &c, color, 8.0)
            }
            "pre" => self.code(e, &c),
            "div" if e.class("highlight") => match e.find(&|e| e.tag == "pre") {
                Some(pre) => self.code(pre, &c),
                None => self.blocks(&e.kids, &c),
            },
            // Diagrams and maps come as their source for a page's script to draw.
            "section" if e.class("js-render-needs-enrichment") => {
                match e.find(&|e| e.tag == "pre") {
                    Some(pre) => self.code(pre, &c),
                    None => Out::default(),
                }
            }
            "section" if e.class("footnotes") => {
                let mut ink = c.ink.sized(12.0 / em);
                ink.style.color = t.muted;
                c.ink = Rc::new(ink);
                c.inset = GAP;
                let mut o = self.boxed(&e.kids, &c);
                let mut rule = Piece::space(GAP + 1.0);
                rule.rect(0.0, 0.0, c.w, 1.0, t.border);
                o.pieces.insert(0, rule);
                o
            }
            "table" => match e.find(&|e| e.class("blob-code-inner")) {
                Some(_) => self.blob(e, &c),
                None => self.table(e, &c),
            },
            "div" if e.class("js-suggested-changes-blob") => {
                let inner = Ctx {
                    w: c.w - 2.0,
                    ..c.clone()
                };
                let mut head = Piece::space(34.0);
                let st = ui(12.0, t.muted);
                head.line(
                    8.0,
                    8.0,
                    18.0,
                    c.w - 16.0,
                    &[crate::piece::span("Suggested change", st)],
                );
                head.rect(0.0, 33.0, c.w - 2.0, 1.0, t.border_strong);
                let mut pieces = vec![head];
                if let Some(tb) = e.find(&|e| e.tag == "table") {
                    pieces.extend(self.blob(tb, &inner).pieces);
                }
                Out {
                    top: 8.0,
                    bottom: GAP,
                    pieces: card(pieces, c.w, 1.0, 0.0, 1.0, t.bg, t.border_strong, 6.0, None),
                    ..Out::default()
                }
            }
            "details" => self.details(e, &c),
            "dt" => {
                let mut ink = Ink::clone(&c.ink);
                (ink.style.weight, ink.style.italic) = (600, true);
                c.ink = Rc::new(ink);
                let mut o = self.blocks(&e.kids, &c);
                o.top = GAP;
                o
            }
            "dd" => {
                let mut o = self.indented(&e.kids, &c, GAP);
                o.bottom = GAP;
                o
            }
            "dl" => {
                let mut o = self.blocks(&e.kids, &c);
                o.bottom = GAP;
                o
            }
            "video" => {
                let url = e
                    .attr("src")
                    .or_else(|| e.find(&|e| e.tag == "source")?.attr("src"));
                let Some(url) = url else {
                    return Out::default();
                };
                let (w, h) = (c.w.min(480.0), c.w.min(480.0) * 9.0 / 16.0);
                let mut p = Piece::space(h.round());
                p.round(0.0, 0.0, w, p.h, 6.0, t.surface_alt, Some(t.border));
                p.icon(
                    "play.circle.fill",
                    w / 2.0 - 20.0,
                    p.h / 2.0 - 20.0,
                    40.0,
                    t.text_secondary,
                );
                p.button(0.0, 0.0, w, p.h, "", Look::Hit, Act::Url(url.to_string()));
                Out {
                    bottom: GAP,
                    pieces: vec![p],
                    ..Out::default()
                }
            }
            _ => self.blocks(&e.kids, &c),
        }
    }

    fn indented(&self, kids: &[Node], c: &Ctx, by: f32) -> Out {
        let c = Ctx {
            w: (c.w - by).max(20.0),
            float: None,
            ..c.clone()
        };
        let mut o = self.blocks(kids, &c);
        o.pieces.iter_mut().for_each(|p| p.shift(by, 0.0));
        o
    }

    fn barred(&self, kids: &[Node], c: &Ctx, bar: Color, pad: f32) -> Out {
        let em = c.ink.style.size;
        let thick = (em * 0.25).round();
        let mut o = self.indented(kids, c, thick + if pad > 0.0 { GAP } else { em });
        // The title carries the bar's colour.
        if pad > 0.0
            && let Some(p) = o.pieces.first_mut()
        {
            for prim in &mut p.prims {
                match prim {
                    Prim::Text { run, .. } => {
                        (run.style.color, run.style.weight) = (bar, 500);
                    }
                    Prim::Glyph { color, .. } => *color = bar,
                    _ => {}
                }
            }
            o.pieces.insert(0, Piece::space(pad));
            o.pieces.push(Piece::space(pad));
        }
        for p in &mut o.pieces {
            p.prims.insert(
                0,
                Prim::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: thick,
                    h: p.h,
                    color: bar,
                    radius: [0.0; 4],
                    border: None,
                },
            );
        }
        (o.top, o.bottom, o.base) = (0.0, GAP, None);
        o
    }

    fn list(&self, e: &El, c: &Ctx) -> Out {
        let t = theme();
        let em = c.ink.style.size;
        let ordered = e.tag == "ol";
        let depth = c.lists;
        let c = Ctx {
            lists: (depth.0 + !ordered as u8, depth.1 + ordered as u8),
            ..c.clone()
        };
        let mut n = e
            .attr("start")
            .and_then(|s| s.parse().ok())
            .unwrap_or(1usize);
        let mut out = Out::default();
        let mut bottom = 0.0f32;
        let all = depth.0 + depth.1;
        for li in e.els().filter(|li| li.tag == "li") {
            if let Some(v) = li.attr("value").and_then(|v| v.parse().ok()) {
                n = v;
            }
            let c = Ctx {
                side: Side::of(li).unwrap_or(c.side),
                ..c.clone()
            };
            let mut o = self.indented(&li.kids, &c, c.inset);
            // A loose item's paragraphs stand apart from the item before.
            if li.els().next().is_some_and(|p| p.tag == "p")
                && li
                    .kids
                    .iter()
                    .take_while(|k| !matches!(k, Node::El(_)))
                    .all(|k| matches!(k, Node::Text(s) if s.trim_ascii().is_empty()))
            {
                o.top = GAP;
            }
            if o.pieces.is_empty() {
                o.pieces.push(Piece::space(em * 1.5));
            }
            let base = o.base.unwrap_or(c.ink.above());
            let mid = base - em * 0.378;
            let p = &mut o.pieces[0];
            let color = c.ink.style.color;
            if li.class("task-list-item") {
                let on = li
                    .find(&|e| e.tag == "input")
                    .is_some_and(|i| i.attr("checked").is_some());
                let (name, color) = if on {
                    ("checkmark.square.fill", t.accent)
                } else {
                    ("square", t.muted)
                };
                p.icon(name, em * 0.6 - 1.0, mid - 4.5, 12.0, color);
            } else if ordered {
                let s = match e.attr("type") {
                    Some("a") => letters(n),
                    Some("A") => letters(n).to_uppercase(),
                    Some("i") => roman(n),
                    Some("I") => roman(n).to_uppercase(),
                    Some("1") => n.to_string(),
                    _ => match all {
                        0 => n.to_string(),
                        1 => roman(n),
                        _ => letters(n),
                    },
                } + ".";
                let style = Style {
                    bg: None,
                    ..c.ink.style
                };
                let w = advance(&s, &style);
                p.line(
                    c.inset - 4.0 - w,
                    mid - 10.5,
                    21.0,
                    w + 1.0,
                    &[crate::piece::span(s, style)],
                );
            } else {
                let (x, y) = (c.inset - 14.0, mid - 1.5);
                match depth.0 + depth.1 {
                    0 => p.round(x, y, 5.0, 5.0, 2.5, color, None),
                    1 => p.round(x, y, 5.0, 5.0, 2.5, Color { a: 0.0, ..color }, Some(color)),
                    _ => p.rect(x, y, 5.0, 5.0, color),
                }
            }
            let apart = if li.class("task-list-item") {
                4.0
            } else {
                em * 0.25
            };
            if out.pieces.is_empty() {
                out.top = o.top;
                out.base = Some(base);
            } else {
                out.pieces.push(Piece::space(bottom.max(o.top).max(apart)));
            }
            bottom = o.bottom;
            out.pieces.append(&mut o.pieces);
            n += 1;
        }
        out.bottom = if all > 0 { bottom } else { bottom.max(GAP) };
        out
    }

    /// Lines of code in a box; the ones that don't fit scroll sideways together.
    fn code(&self, pre: &El, c: &Ctx) -> Out {
        let t = theme();
        let mut runs = Vec::new();
        code_runs(&pre.kids, self.dark, None, None, &mut runs);
        let mut lines: Vec<Vec<CodeRun>> = vec![Vec::new()];
        for (s, f, b) in runs {
            for (i, part) in s.split('\n').enumerate() {
                if i > 0 {
                    lines.push(Vec::new());
                }
                if let (false, Some(l)) = (part.is_empty(), lines.last_mut()) {
                    l.push((part.to_string(), f, b));
                }
            }
        }
        if lines.len() > 1 && lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        let st = mono(SIZE * 0.85, t.text);
        let pieces = lines
            .iter()
            .map(|l| {
                let mut p = Piece::space(17.0);
                code_line(&mut p, l, GAP, 17.0, st);
                p
            })
            .collect();
        let pieces = self.sideways(pieces, pre.id, c, GAP);
        Out {
            bottom: GAP,
            pieces: card(
                pieces,
                c.w,
                0.0,
                GAP,
                GAP,
                t.surface_alt,
                t.surface_alt,
                6.0,
                None,
            ),
            ..Out::default()
        }
    }

    fn sideways(&self, pieces: Vec<Piece>, id: usize, c: &Ctx, pad: f32) -> Vec<Piece> {
        let need = right_edge(&pieces) + pad;
        if c.narrow {
            return Vec::from([Piece::space(1.0)]);
        }
        if need <= c.w + 0.5 || c.measuring {
            return pieces;
        }
        let key = format!("sideways:{:x}:{id}", self.doc);
        let wrap = |inner: Piece| {
            let mut p = Piece::space(inner.h);
            p.prims.push(Prim::Scroll {
                key: key.clone(),
                x: 0.0,
                y: 0.0,
                w: c.w,
                content: need,
                inner,
            });
            p
        };
        pieces.into_iter().map(wrap).collect()
    }

    /// Changed or quoted lines of a file.
    fn blob(&self, table: &El, c: &Ctx) -> Out {
        let t = theme();
        let mut rows = Vec::new();
        table.all("tr", &mut rows);
        let mut pieces = Vec::new();
        let numbered = |r: &El| {
            let n = r.find(&|e| e.class("blob-num"))?;
            let n = n.attr("data-line-number")?;
            n.parse::<u32>().is_ok().then(|| n.to_string())
        };
        let left = if rows.iter().any(|r| numbered(r).is_some()) {
            48.0
        } else {
            8.0
        };
        for r in rows {
            let Some(code) = r.find(&|e| e.class("blob-code-inner")) else {
                continue;
            };
            let (bg, sign) = if code.class("blob-code-deletion") {
                (Some(t.del_bg), "-")
            } else if code.class("blob-code-addition") {
                (Some(t.add_bg), "+")
            } else {
                (None, " ")
            };
            let mut p = Piece::space(24.0);
            if let Some(bg) = bg {
                p.rect(0.0, 0.0, 10_000.0, p.h, bg);
            }
            let faint = mono(12.0, t.muted);
            let number = numbered(r).unwrap_or_default();
            p.line_end(40.0, 0.0, p.h, &[crate::piece::span(number, faint)]);
            p.line(left, 0.0, p.h, 20.0, &[crate::piece::span(sign, faint)]);
            let mut runs = Vec::new();
            code_runs(&code.kids, self.dark, None, None, &mut runs);
            code_line(&mut p, &runs, left + 14.0, 24.0, mono(12.0, t.text));
            // Whatever is past the edge scrolls, so the colour behind it stops with the widest line.
            pieces.push(p);
        }
        let reach = (right_edge(&pieces) + 8.0).max(c.w);
        for r in pieces.iter_mut().flat_map(|p| &mut p.prims) {
            if let Prim::Rect { w, .. } = r {
                *w = w.min(reach);
            }
        }
        Out {
            bottom: GAP,
            pieces: self.sideways(pieces, table.id, c, 8.0),
            ..Out::default()
        }
    }

    fn table(&self, e: &El, c: &Ctx) -> Out {
        const PAD: f32 = 13.0;
        let t = theme();
        let mut rows: Vec<(bool, Vec<&El>)> = Vec::new();
        let mut trs = Vec::new();
        e.all("tr", &mut trs);
        let heads = e.find(&|e| e.tag == "thead").map_or(0, |h| {
            let mut n = Vec::new();
            h.all("tr", &mut n);
            n.len()
        });
        for (i, tr) in trs.iter().enumerate() {
            let cells = tr.els().filter(|c| matches!(c.tag.as_str(), "td" | "th"));
            rows.push((i >= heads && (i - heads) % 2 == 1, cells.collect()));
        }
        let span_of = |cell: &El| {
            cell.attr("colspan")
                .and_then(|s| s.parse().ok())
                .unwrap_or(1usize)
                .clamp(1, 50)
        };
        let n = rows
            .iter()
            .map(|(_, r)| r.iter().map(|c| span_of(c)).sum::<usize>())
            .max()
            .unwrap_or(0);
        if n == 0 {
            return Out::default();
        }
        let of = |cell: &El, w: f32, narrow: bool, measuring: bool| {
            let mut c = Ctx {
                w,
                narrow,
                measuring,
                float: None,
                side: Side::Left,
                ..c.clone()
            };
            if cell.tag == "th" {
                let mut ink = Ink::clone(&c.ink);
                ink.style.weight = 600;
                c.ink = Rc::new(ink);
                c.side = Side::Center;
            }
            c.side = Side::of(cell).unwrap_or(c.side);
            self.boxed(&cell.kids, &c)
        };
        let (mut least, mut most) = (vec![0.0f32; n], vec![0.0f32; n]);
        for (_, r) in &rows {
            let mut at = 0;
            for cell in r {
                let span = span_of(cell);
                if span == 1 {
                    least[at] = least[at].max(right_edge(&of(cell, 1.0, true, true).pieces).ceil());
                    most[at] =
                        most[at].max(right_edge(&of(cell, 10_000.0, false, true).pieces).ceil());
                }
                at += span;
            }
        }
        let room = c.w - n as f32 * (2.0 * PAD + 1.0) - 1.0;
        let (lo, hi): (f32, f32) = (least.iter().sum(), most.iter().sum());
        let widths: Vec<f32> = if hi <= room {
            most
        } else if lo < room {
            let k = (room - lo) / (hi - lo);
            least
                .iter()
                .zip(&most)
                .map(|(l, m)| l + (m - l) * k)
                .collect()
        } else {
            least
        };
        let left = |i: usize| widths[..i].iter().map(|w| w + 2.0 * PAD + 1.0).sum::<f32>();
        let total = left(n) + 1.0;
        let line = t.border_strong;
        let last = rows.len() - 1;
        let pieces: Vec<Piece> = rows
            .iter()
            .enumerate()
            .map(|(i, (even, cells))| {
                let mut p = Piece::default();
                let mut at = 0;
                let mut laid = Vec::new();
                for cell in cells {
                    let span = span_of(cell);
                    let w = left((at + span).min(n)) - left(at) - 2.0 * PAD - 1.0;
                    let inner = Piece::joined(of(cell, w + 0.5, false, false).pieces);
                    p.h = p.h.max(inner.h + 13.0);
                    laid.push((at, inner));
                    at += span;
                }
                if *even {
                    p.rect(0.0, 0.0, total, p.h, t.surface_alt);
                }
                p.rect(0.0, 0.0, total, 1.0, line);
                for (at, mut inner) in laid {
                    let x = left(at);
                    p.rect(x, 0.0, 1.0, p.h, line);
                    inner.shift(x + 1.0 + PAD, 1.0 + (p.h - 1.0 - inner.h) / 2.0);
                    p.prims.append(&mut inner.prims);
                }
                p.rect(total - 1.0, 0.0, 1.0, p.h, line);
                if i == last {
                    p.h += 1.0;
                    p.rect(0.0, p.h - 1.0, total, 1.0, line);
                }
                p
            })
            .collect();
        let pieces = if total > c.w + 0.5 {
            self.sideways(pieces, e.id, c, PAD + 1.0)
        } else {
            pieces
        };
        Out {
            bottom: GAP,
            pieces,
            ..Out::default()
        }
    }

    fn details(&self, e: &El, c: &Ctx) -> Out {
        let id = format!("{:x}:{}", self.doc, e.id);
        let open = e.attr("open").is_some() != self.app.flipped.contains(&id);
        let mut out = Out {
            bottom: GAP,
            ..Out::default()
        };
        let summary = e.els().find(|s| s.tag == "summary");
        // The words fold it too, not only the space around them.
        let mut ink = Ink::clone(&c.ink);
        ink.link = Some(Act::Flip(id.clone()));
        let inner = Ctx {
            w: c.w - 15.0,
            float: None,
            ink: Rc::new(ink),
            ..c.clone()
        };
        let mut head = match summary {
            Some(s) => {
                self.inline(&s.kids.iter().collect::<Vec<_>>(), &inner)
                    .pieces
            }
            None => self.inline(&[&Node::Text("Details".into())], &inner).pieces,
        };
        let titled = summary.is_some_and(|s| {
            s.els()
                .any(|e| heading(&e.tag).is_some_and(|(_, ruled)| !ruled))
        });
        let last = head.len().saturating_sub(1);
        for (i, p) in head.iter_mut().enumerate() {
            p.shift(15.0, 0.0);
            if i == 0 {
                let name = if open {
                    "arrowtriangle.down.fill"
                } else {
                    "arrowtriangle.right.fill"
                };
                p.icon(name, 0.0, p.h / 2.0 - 4.0, 10.0, c.ink.style.color);
            }
            // A heading in a summary keeps its margins.
            if titled && i == 0 {
                p.shift(0.0, 24.0);
                p.h += 24.0;
            }
            if titled && i == last {
                p.h += GAP;
            }
            let hit = Prim::Button {
                x: 0.0,
                y: 0.0,
                w: c.w,
                h: p.h,
                label: String::new(),
                act: Act::Flip(id.clone()),
                look: Look::Hit,
            };
            p.prims.insert(0, hit);
        }
        out.pieces = head;
        if open {
            let rest = e
                .kids
                .iter()
                .position(|k| matches!(k, Node::El(s) if s.tag == "summary"));
            let rest = &e.kids[rest.map_or(0, |i| i + 1)..];
            let mut o = self.blocks(
                rest,
                &Ctx {
                    float: None,
                    ..c.clone()
                },
            );
            out.pieces.push(Piece::space(o.top));
            out.pieces.append(&mut o.pieces);
            out.bottom = out.bottom.max(o.bottom);
        }
        out
    }
}

/// Cuts the words `from..to`, too long for any line, so the line can end inside them.
fn split(list: &mut Vec<Atom>, from: usize, to: usize, w: f32) -> bool {
    let mut parts: Vec<Atom> = Vec::new();
    let mut used = 0.0;
    for a in &list[from..to] {
        let What::Text(s) = &a.what else {
            used += a.w;
            parts.push(a.clone());
            continue;
        };
        let mut start = 0;
        let mut width = 0.0;
        let mut buf = [0; 4];
        let mut put = |s: &str, w: f32, free: bool| {
            parts.push(Atom {
                what: What::Text(s.into()),
                w,
                free,
                ..a.clone()
            });
        };
        for (i, c) in s.char_indices() {
            let cw = advance(c.encode_utf8(&mut buf), &a.ink.style);
            if used + cw > w && i > start {
                put(&s[start..i], width, start > 0 || a.free);
                (start, width, used) = (i, 0.0, 0.0);
            }
            width += cw;
            used += cw;
        }
        put(&s[start..], width, start > 0 || a.free);
    }
    let cut = parts.len() > to - from;
    list.splice(from..to, parts);
    cut
}

/// A body, `w` points wide.
pub fn body(app: &SupApp, text: &str, html: &str, w: f32) -> Vec<Piece> {
    let t = theme();
    let d = doc(text, html);
    let lay = Lay {
        app,
        doc: d.key,
        dark: t.is_dark,
    };
    let ink = Rc::new(Ink::new(ui(SIZE, mix(t.text, t.text_bright, 0.35))));
    let c = Ctx {
        w,
        ink,
        side: Side::Left,
        narrow: false,
        measuring: false,
        inset: SIZE * 2.0,
        lists: (0, 0),
        float: None,
    };
    lay.boxed(&d.root.kids, &c).pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(nodes: &[Node]) -> String {
        let mut s = String::new();
        for n in nodes {
            match n {
                Node::Text(t) => s.push_str(t),
                Node::El(e) => {
                    s += &format!("<{}>", e.tag);
                    s += &words(&e.kids);
                    s += "</>";
                }
            }
        }
        s
    }

    #[test]
    fn html_parses_as_written() {
        let s = r#"<p dir="auto">a &amp; b&#39;s<br>x <a href="u?a=1&amp;b=>">l</a><img src='i'></p><!-- <b> --> t"#;
        let n = parse(s);
        assert_eq!(words(&n), "<p>a & b's<br></>x <a>l</><img></></> t");
        let Node::El(p) = &n[0] else { panic!() };
        let a = p.find(&|e| e.tag == "a").unwrap();
        assert_eq!(a.attr("href"), Some("u?a=1&b=>"));
    }

    #[test]
    fn broken_html_is_read_as_far_as_it_goes() {
        for s in [
            "<",
            "<p",
            "a<b>c",
            "</p>x",
            "<p a=\"",
            "&",
            "&#xZZ;",
            "&é;",
            "<!--",
            "<a b='c' /é>",
        ] {
            parse(s);
        }
        assert_eq!(
            words(&parse("<ul><li>a<li>b</ul>c")),
            "<ul><li>a<li>b</></></>c"
        );
        parse(&"<div>".repeat(100_000));
    }

    #[test]
    fn a_picture_is_named_by_what_does_not_change() {
        let d = doc(
            "",
            r#"<picture><source media="(prefers-color-scheme: dark)" srcset="https://camo/d" data-canonical-src="https://x/d.svg"><source media="(prefers-color-scheme: light)" srcset="https://camo/l"><img src="https://camo/l" alt="A"></picture>
            <img src="https://private-user-images.githubusercontent.com/1/2.png?jwt=abc">"#,
        );
        let of = |dark| -> Vec<(String, String)> {
            let jobs = d.images(dark).into_iter();
            jobs.map(|j| (j.key, j.download_url)).collect()
        };
        assert_eq!(
            of(true)[0],
            ("https://x/d.svg".into(), "https://camo/d".into())
        );
        assert_eq!(of(false)[0].1, "https://camo/l");
        assert!(of(true)[1].0.ends_with("/2.png") && of(true)[1].1.ends_with("jwt=abc"));
    }

    #[test]
    fn counting_as_lists_do() {
        assert_eq!((roman(4), roman(19)), ("iv".into(), "xix".into()));
        assert_eq!((letters(1), letters(27)), ("a".into(), "aa".into()));
    }
}
