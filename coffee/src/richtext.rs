//! Mixed-style text. A Coffee text node has one style, so lines are broken here and each run placed.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use coffee::{Color, Font, text_advance};

use crate::app::Act;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub font: Font,
    pub size: f32,
    pub weight: u16,
    pub italic: bool,
    pub color: Color,
    pub bg: Option<Color>,
}

impl Style {
    pub fn new(font: Font, size: f32, color: Color) -> Self {
        Self {
            font,
            size,
            weight: 400,
            italic: false,
            color,
            bg: None,
        }
    }
    pub fn weight(self, weight: u16) -> Self {
        Self { weight, ..self }
    }
}

#[derive(Clone, Debug)]
pub struct Span {
    pub text: String,
    pub style: Style,
    pub link: Option<Act>,
}

#[derive(Clone, Debug)]
pub struct Run {
    pub x: f32,
    pub w: f32,
    pub text: String,
    pub style: Style,
    pub link: Option<Act>,
}

const MAX_CACHED: usize = 60_000;

/// Width of `s` on one line, spaces at its end included (Coffee leaves those out).
pub fn advance(s: &str, st: &Style) -> f32 {
    thread_local! {
        static CACHE: RefCell<HashMap<u64, f32>> = RefCell::new(HashMap::new());
    }
    if s.is_empty() {
        return 0.0;
    }
    let mut h = DefaultHasher::new();
    (s, st.size.to_bits(), st.weight, st.font).hash(&mut h);
    let key = h.finish();
    if let Some(w) = CACHE.with_borrow(|c| c.get(&key).copied()) {
        return w;
    }
    let raw = |s: &str| text_advance(s, st.size, st.weight, st.font);
    let body = s.trim_end_matches([' ', '\u{a0}']);
    let tail = s[body.len()..].chars().count();
    let mut w = if body.is_empty() { 0.0 } else { raw(body) };
    if tail > 0 {
        w += tail as f32 * (raw("a a") - raw("a") * 2.0);
    }
    CACHE.with_borrow_mut(|c| {
        if c.len() >= MAX_CACHED {
            c.clear();
        }
        c.insert(key, w);
    });
    w
}

struct Atom<'a> {
    text: &'a str,
    span: usize,
    kind: AtomKind,
    w: f32,
}

#[derive(PartialEq, Clone, Copy)]
enum AtomKind {
    Word,
    Space,
    Newline,
}

fn atoms(spans: &[Span]) -> Vec<Atom<'_>> {
    let kind = |c: char| match c {
        '\n' | '\u{2028}' => AtomKind::Newline,
        c if c.is_whitespace() && c != '\u{a0}' && c != '\u{200a}' => AtomKind::Space,
        _ => AtomKind::Word,
    };
    let mut out = Vec::new();
    for (span, s) in spans.iter().enumerate() {
        let mut start = 0;
        while let Some(first) = s.text[start..].chars().next() {
            let k = kind(first);
            let len = match k {
                AtomKind::Newline => first.len_utf8(),
                _ => s.text[start..]
                    .find(|c| kind(c) != k)
                    .unwrap_or(s.text.len() - start),
            };
            let text = &s.text[start..start + len];
            let w = if k == AtomKind::Newline {
                0.0
            } else {
                advance(text, &s.style)
            };
            out.push(Atom {
                text,
                span,
                kind: k,
                w,
            });
            start += len;
        }
    }
    out
}

struct Lines<'a> {
    spans: &'a [Span],
    done: Vec<Vec<Run>>,
    line: Vec<(usize, String)>,
    w: f32,
}

impl Lines<'_> {
    fn add(&mut self, span: usize, text: &str, w: f32) {
        match self.line.last_mut() {
            Some((s, t)) if *s == span => t.push_str(text),
            _ => self.line.push((span, text.to_string())),
        }
        self.w += w;
    }

    fn end(&mut self) {
        let mut x = 0.0;
        let mut line = std::mem::take(&mut self.line);
        if let Some((_, t)) = line.last_mut() {
            t.truncate(t.trim_end_matches(' ').len());
        }
        let runs = line
            .into_iter()
            .filter(|(_, t)| !t.is_empty())
            .map(|(i, text)| {
                let s = &self.spans[i];
                let w = advance(&text, &s.style);
                let run = Run {
                    x,
                    w,
                    text,
                    style: s.style,
                    link: s.link.clone(),
                };
                x += w;
                run
            });
        let runs = runs.collect();
        self.done.push(runs);
        self.w = 0.0;
    }
}

/// Breaks `spans` into lines no wider than `width`, at spaces where it can.
pub fn wrap(spans: &[Span], width: f32) -> Vec<Vec<Run>> {
    let atoms = atoms(spans);
    let mut out = Lines {
        spans,
        done: Vec::new(),
        line: Vec::new(),
        w: 0.0,
    };
    let mut i = 0;
    while i < atoms.len() {
        match atoms[i].kind {
            AtomKind::Newline => {
                out.end();
                i += 1;
            }
            AtomKind::Space => {
                // Never starts a wrapped line.
                if !out.line.is_empty() {
                    out.add(atoms[i].span, atoms[i].text, atoms[i].w);
                }
                i += 1;
            }
            AtomKind::Word => {
                // A word may span styles: `code`: breaks as one.
                let end = atoms[i..]
                    .iter()
                    .position(|a| a.kind != AtomKind::Word)
                    .map_or(atoms.len(), |n| i + n);
                let word = &atoms[i..end];
                let w: f32 = word.iter().map(|a| a.w).sum();
                if !out.line.is_empty() && out.w + w > width {
                    out.end();
                }
                if w <= width {
                    word.iter().for_each(|a| out.add(a.span, a.text, a.w));
                } else {
                    for a in word {
                        let mut buf = [0; 4];
                        for c in a.text.chars() {
                            let c = c.encode_utf8(&mut buf);
                            let cw = advance(c, &spans[a.span].style);
                            if !out.line.is_empty() && out.w + cw > width {
                                out.end();
                            }
                            out.add(a.span, c, cw);
                        }
                    }
                }
                i = end;
            }
        }
    }
    if !out.line.is_empty() || out.done.is_empty() {
        out.end();
    }
    out.done
}

/// `s`, or as much of it as fits in `max` with "…" after it.
pub fn fit(s: &str, st: &Style, max: f32) -> String {
    if advance(s, st) <= max + 0.5 {
        return s.to_string();
    }
    let room = max - advance("…", st);
    let mut w = 0.0;
    let mut end = 0;
    for (i, c) in s.char_indices() {
        let mut buf = [0; 4];
        w += advance(c.encode_utf8(&mut buf), st);
        if w > room {
            break;
        }
        end = i + c.len_utf8();
    }
    format!("{}…", s[..end].trim_end())
}
