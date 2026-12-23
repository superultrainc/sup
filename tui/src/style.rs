//! Colors, styled text and boxes, with downgrades for terminals without truecolor.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use crate::ansi;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Color {
    None,
    /// A terminal palette color; the low 16 follow the user's theme.
    Idx(u8),
    Rgb(u8, u8, u8),
}

/// `rgb(0xe6edf3)`.
pub const fn rgb(hex: u32) -> Color {
    Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Profile {
    Plain = 0,
    Ansi16 = 1,
    Ansi256 = 2,
    TrueColor = 3,
}

static PROFILE: AtomicU8 = AtomicU8::new(Profile::TrueColor as u8);

pub fn profile() -> Profile {
    match PROFILE.load(Ordering::Relaxed) {
        0 => Profile::Plain,
        1 => Profile::Ansi16,
        2 => Profile::Ansi256,
        _ => Profile::TrueColor,
    }
}

/// Call before the first `sty`: painters are cached per profile.
pub fn set_profile(p: Profile) {
    PROFILE.store(p as u8, Ordering::Relaxed);
    SHARED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    PAINTERS.with_borrow_mut(HashMap::clear);
}

/// Picks the color profile from the environment, the way termenv does.
pub fn detect_profile(env: impl Fn(&str) -> String) -> Profile {
    if !env("NO_COLOR").is_empty() {
        return Profile::Plain;
    }
    if env("GOOGLE_CLOUD_SHELL") == "true" {
        return Profile::TrueColor;
    }
    let term = env("TERM");
    match env("COLORTERM").to_ascii_lowercase().as_str() {
        "24bit" | "truecolor" => {
            // tmux passes truecolor through; screen doesn't.
            if term.starts_with("screen") && env("TERM_PROGRAM") != "tmux" {
                return Profile::Ansi256;
            }
            return Profile::TrueColor;
        }
        "yes" | "true" => return Profile::Ansi256,
        _ => {}
    }
    match term.as_str() {
        "xterm-kitty" | "wezterm" | "xterm-ghostty" => Profile::TrueColor,
        "linux" => Profile::Ansi16,
        t if t.contains("256color") => Profile::Ansi256,
        t if t.contains("color") || t.contains("ansi") => Profile::Ansi16,
        _ => Profile::Plain,
    }
}

const LEVELS: [u8; 6] = [0, 0x5f, 0x87, 0xaf, 0xd7, 0xff];

const BASE16: [(u8, u8, u8); 16] = [
    (0x00, 0x00, 0x00),
    (0x80, 0x00, 0x00),
    (0x00, 0x80, 0x00),
    (0x80, 0x80, 0x00),
    (0x00, 0x00, 0x80),
    (0x80, 0x00, 0x80),
    (0x00, 0x80, 0x80),
    (0xc0, 0xc0, 0xc0),
    (0x80, 0x80, 0x80),
    (0xff, 0x00, 0x00),
    (0x00, 0xff, 0x00),
    (0xff, 0xff, 0x00),
    (0x00, 0x00, 0xff),
    (0xff, 0x00, 0xff),
    (0x00, 0xff, 0xff),
    (0xff, 0xff, 0xff),
];

/// The usual RGB value of a 256-palette color.
pub fn palette_rgb(i: u8) -> (u8, u8, u8) {
    match i {
        0..=15 => BASE16[i as usize],
        16..=231 => {
            let n = i - 16;
            (
                LEVELS[(n / 36) as usize],
                LEVELS[(n / 6 % 6) as usize],
                LEVELS[(n % 6) as usize],
            )
        }
        _ => {
            let v = 8 + 10 * (i - 232);
            (v, v, v)
        }
    }
}

/// Perceptually weighted squared distance ("redmean").
fn distance(a: (u8, u8, u8), b: (u8, u8, u8)) -> i32 {
    let mean = (a.0 as i32 + b.0 as i32) / 2;
    let (r, g, b) = (
        a.0 as i32 - b.0 as i32,
        a.1 as i32 - b.1 as i32,
        a.2 as i32 - b.2 as i32,
    );
    (((512 + mean) * r * r) >> 8) + 4 * g * g + (((767 - mean) * b * b) >> 8)
}

fn nearest(c: (u8, u8, u8), from: std::ops::RangeInclusive<u8>) -> u8 {
    from.min_by_key(|&i| distance(c, palette_rgb(i)))
        .unwrap_or(0)
}

/// The SGR parameters for `c`, or `None` if this profile can't show it.
fn sequence(c: Color, bg: bool) -> Option<String> {
    let base = if bg { 48 } else { 38 };
    let low = |i: u8| {
        let i = i as u32 + if bg { 10 } else { 0 };
        let raw = i - if bg { 10 } else { 0 };
        Some(if raw < 8 { i + 30 } else { i - 8 + 90 }.to_string())
    };
    match (c, profile()) {
        (Color::None, _) | (_, Profile::Plain) => None,
        (Color::Idx(i), _) if i < 16 => low(i),
        (Color::Idx(i), Profile::Ansi16) => low(nearest(palette_rgb(i), 0..=15)),
        (Color::Idx(i), _) => Some(format!("{base};5;{i}")),
        (Color::Rgb(r, g, b), Profile::Ansi16) => low(nearest((r, g, b), 0..=15)),
        (Color::Rgb(r, g, b), Profile::Ansi256) => {
            Some(format!("{base};5;{}", nearest((r, g, b), 16..=255)))
        }
        (Color::Rgb(r, g, b), Profile::TrueColor) => Some(format!("{base};2;{r};{g};{b}")),
    }
}

/// Everything a painter can set.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Attrs {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub faint: bool,
}

impl Default for Attrs {
    fn default() -> Self {
        Attrs {
            fg: Color::None,
            bg: Color::None,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            faint: false,
        }
    }
}

impl Attrs {
    pub fn painter(self) -> &'static Painter {
        PAINTERS.with_borrow_mut(|m| *m.entry(self).or_insert_with(|| shared_painter(self)))
    }
}

/// A style's opening codes, built once so per-token rendering stays cheap.
#[derive(Debug)]
pub struct Painter {
    prefix: String,
}

type Painters = HashMap<Attrs, &'static Painter, BuildHasherDefault<StyleHasher>>;

static SHARED: LazyLock<Mutex<Painters>> = LazyLock::new(Default::default);

thread_local! {
    /// This thread's copy of `SHARED`, so most lookups take no lock.
    static PAINTERS: RefCell<Painters> = RefCell::default();
}

fn shared_painter(attrs: Attrs) -> &'static Painter {
    let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
    // Leaked: there are only a few hundred distinct styles, and Copy painters keep call sites simple.
    shared
        .entry(attrs)
        .or_insert_with(|| Box::leak(Box::new(Painter::new(attrs))))
}

/// Every styled token looks its painter up, and SipHash was most of that. The keys
/// are our own few styles, so a plain multiply-and-rotate is enough.
#[derive(Default)]
struct StyleHasher(u64);

impl Hasher for StyleHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(b.into());
        }
    }
    fn write_u8(&mut self, n: u8) {
        self.write_u64(n.into());
    }
    fn write_isize(&mut self, n: isize) {
        self.write_u64(n as u64);
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

impl Painter {
    fn new(a: Attrs) -> Painter {
        let mut codes: Vec<String> = Vec::new();
        if profile() != Profile::Plain {
            for (on, code) in [
                (a.bold, "1"),
                (a.faint, "2"),
                (a.italic, "3"),
                (a.underline, "4"),
                (a.strike, "9"),
            ] {
                if on {
                    codes.push(code.to_string());
                }
            }
        }
        codes.extend(sequence(a.fg, false));
        codes.extend(sequence(a.bg, true));
        Painter {
            prefix: if codes.is_empty() {
                String::new()
            } else {
                format!("\x1b[{}m", codes.join(";"))
            },
        }
    }

    pub fn render(&self, s: &str) -> String {
        let mut out = String::with_capacity(self.prefix.len() + s.len() + 4);
        self.push(&mut out, s);
        out
    }

    /// Appends what `body` writes, styled, so callers need no string of their own.
    pub fn wrap(&self, out: &mut String, body: impl FnOnce(&mut String)) {
        let start = out.len();
        out.push_str(&self.prefix);
        let opened = out.len();
        body(out);
        if out.len() == opened {
            out.truncate(start);
        } else if !self.prefix.is_empty() {
            out.push_str("\x1b[0m");
        }
    }

    /// Appends styled `s` to `out`.
    pub fn push(&self, out: &mut String, s: &str) {
        if s.is_empty() || self.prefix.is_empty() {
            out.push_str(s);
            return;
        }
        out.push_str(&self.prefix);
        out.push_str(s);
        out.push_str("\x1b[0m");
    }
}

/// The cached painter for a foreground, background and weight.
pub fn sty(fg: Color, bg: Color, bold: bool, italic: bool) -> &'static Painter {
    Attrs {
        fg,
        bg,
        bold,
        italic,
        ..Attrs::default()
    }
    .painter()
}

/// Foreground only.
pub fn fg(c: Color) -> &'static Painter {
    sty(c, Color::None, false, false)
}

/// Bold foreground.
pub fn bold(c: Color) -> &'static Painter {
    sty(c, Color::None, true, false)
}

/// Shorthand for a palette color.
pub const fn idx(i: u8) -> Color {
    Color::Idx(i)
}

/// A rounded box around `lines`, padded by `pad_y` rows and `pad_x` columns.
/// `inner` is the width between the borders; `None` fits the content.
pub fn rounded_box(
    lines: &[String],
    border: Color,
    pad_y: usize,
    pad_x: usize,
    inner: Option<usize>,
) -> Vec<String> {
    let content = lines.iter().map(|l| ansi::width(l)).max().unwrap_or(0);
    let inner = inner.unwrap_or(content + 2 * pad_x);
    let bs = fg(border);
    let side = bs.render("│");
    let room = inner.saturating_sub(2 * pad_x);
    let gap = ansi::spaces(pad_x);
    let blank = format!("{side}{}{side}", ansi::spaces(inner));
    let mut out = vec![bs.render(&format!("╭{}╮", "─".repeat(inner)))];
    out.extend(std::iter::repeat_n(blank.clone(), pad_y));
    for l in lines {
        out.push(format!("{side}{gap}{}{gap}{side}", ansi::fit(l, room)));
    }
    out.extend(std::iter::repeat_n(blank, pad_y));
    out.push(bs.render(&format!("╰{}╯", "─".repeat(inner))));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_profiles() {
        let env = |pairs: &'static [(&str, &str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map_or(String::new(), |(_, v)| v.to_string())
            }
        };
        let cases: &[(&'static [(&str, &str)], Profile)] = &[
            (
                &[("COLORTERM", "truecolor"), ("TERM", "xterm")],
                Profile::TrueColor,
            ),
            (
                &[("COLORTERM", "truecolor"), ("TERM", "screen")],
                Profile::Ansi256,
            ),
            (
                &[
                    ("COLORTERM", "truecolor"),
                    ("TERM", "screen-256color"),
                    ("TERM_PROGRAM", "tmux"),
                ],
                Profile::TrueColor,
            ),
            (&[("TERM", "xterm-256color")], Profile::Ansi256),
            (&[("TERM", "xterm-ghostty")], Profile::TrueColor),
            (&[("TERM", "linux")], Profile::Ansi16),
            (&[("TERM", "dumb")], Profile::Plain),
            (
                &[("TERM", "xterm-kitty"), ("NO_COLOR", "1")],
                Profile::Plain,
            ),
        ];
        for (pairs, want) in cases {
            assert_eq!(detect_profile(env(pairs)), *want, "{pairs:?}");
        }
    }

    #[test]
    fn renders_codes() {
        assert_eq!(
            sty(idx(205), Color::None, true, false).render("x"),
            "\x1b[1;38;5;205mx\x1b[0m"
        );
        assert_eq!(
            sty(idx(15), idx(160), true, false).render("x"),
            "\x1b[1;97;48;5;160mx\x1b[0m"
        );
        assert_eq!(
            fg(rgb(0xe6edf3)).render("x"),
            "\x1b[38;2;230;237;243mx\x1b[0m"
        );
        assert_eq!(fg(Color::None).render("x"), "x");
        assert_eq!(nearest((0x8b, 0x94, 0x9e), 16..=255), 246);
    }

    #[test]
    fn boxes_are_rectangular() {
        let b = rounded_box(&["ab".into(), "日本".into()], idx(141), 1, 2, None);
        assert_eq!(b.len(), 6);
        assert!(b.iter().all(|l| ansi::width(l) == 10));
    }
}
