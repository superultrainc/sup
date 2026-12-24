//! Width, truncation and stripping for strings that carry terminal escape codes.

use std::borrow::Cow;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Length in bytes of the escape sequence at the start of `s` (which begins with ESC).
fn escape_len(s: &str) -> usize {
    let b = s.as_bytes();
    match b.get(1) {
        Some(b'[') => {
            for (i, &c) in b.iter().enumerate().skip(2) {
                if (0x40..=0x7e).contains(&c) {
                    return i + 1;
                }
            }
            b.len()
        }
        // OSC, DCS, APC, PM and SOS run to ST (or BEL).
        Some(b']' | b'P' | b'_' | b'^' | b'X') => {
            let mut i = 2;
            while i < b.len() {
                if b[i] == 0x07 {
                    return i + 1;
                }
                if b[i] == 0x1b && b.get(i + 1) == Some(&b'\\') {
                    return i + 2;
                }
                i += 1;
            }
            b.len()
        }
        Some(c) if c.is_ascii() => 2,
        _ => 1,
    }
}

/// A piece of a styled string: an escape sequence, or one visible cluster and its width.
pub enum Piece<'a> {
    Escape(&'a str),
    Text(&'a str, usize),
}

pub struct Pieces<'a>(&'a str);

/// Splits a styled string into escapes and grapheme clusters.
pub fn pieces(s: &str) -> Pieces<'_> {
    Pieces(s)
}

impl<'a> Iterator for Pieces<'a> {
    type Item = Piece<'a>;

    fn next(&mut self) -> Option<Piece<'a>> {
        let s = self.0;
        let first = *s.as_bytes().first()?;
        if first == 0x1b {
            let (esc, rest) = s.split_at(escape_len(s));
            self.0 = rest;
            return Some(Piece::Escape(esc));
        }
        // ASCII followed by ASCII is always its own cluster (CRLF aside, which has no width).
        if first.is_ascii() && s.as_bytes().get(1).is_none_or(u8::is_ascii) {
            let (c, rest) = s.split_at(1);
            self.0 = rest;
            return Some(Piece::Text(c, usize::from((0x20..0x7f).contains(&first))));
        }
        let g = s.graphemes(true).next()?;
        self.0 = &s[g.len()..];
        Some(Piece::Text(g, cluster_width(g)))
    }
}

/// Cells one grapheme cluster takes; never more than two.
pub fn cluster_width(g: &str) -> usize {
    if g.len() == 1 {
        return usize::from((0x20..0x7f).contains(&g.as_bytes()[0]));
    }
    g.width().min(2)
}

pub fn is_plain_ascii(s: &str) -> bool {
    s.bytes().all(|b| (0x20..0x7f).contains(&b))
}

/// Cells `s` takes on screen, ignoring escape codes.
pub fn width(s: &str) -> usize {
    let mut rest = s;
    let mut width = 0;
    loop {
        // Printable ASCII is one cell a byte, so count whole runs of it. The last byte of a
        // run may belong to a cluster with what follows, so that is left to `pieces`.
        let run = plain_prefix(rest.as_bytes());
        if run == rest.len() {
            return width + run;
        }
        // Borders and rules are long runs of one-cell box drawing, which needs no segmenting.
        let (boxes, len) = box_run(&rest.as_bytes()[run..]);
        if boxes > 0 {
            width += run + boxes;
            rest = &rest[run + len..];
            continue;
        }
        let run = run.saturating_sub(usize::from(!rest.as_bytes()[run].is_ascii()));
        width += run;
        let mut tail = pieces(&rest[run..]);
        if let Some(Piece::Text(_, w)) = tail.next() {
            width += w;
        }
        rest = tail.0;
    }
}

/// The box drawing, block and shape characters (U+2500..U+25BF) at the start of `b` that
/// stand alone, and their length in bytes. What follows one of them can't join it if it
/// is ASCII or another of them; the last before anything else is left to `pieces`.
fn box_run(b: &[u8]) -> (usize, usize) {
    let is_box = |at: usize| matches!(b.get(at..at + 3), Some([0xe2, 0x94..=0x96, _]));
    let mut n = 0;
    while is_box(n * 3) {
        n += 1;
    }
    if n > 0 && b.get(n * 3).is_some_and(|b| !b.is_ascii()) {
        n -= 1;
    }
    (n, n * 3)
}

/// Bytes of printable ASCII at the start of `b`, sixteen at a time while they last.
pub(crate) fn plain_prefix(b: &[u8]) -> usize {
    let plain = |x: &u8| x.wrapping_sub(0x20) < 0x5f;
    let mut run = 0;
    for chunk in b.as_chunks::<16>().0 {
        if !chunk.iter().fold(true, |all, x| all & plain(x)) {
            break;
        }
        run += 16;
    }
    run + b[run..].iter().take_while(|x| plain(x)).count()
}

/// `s` without its escape codes.
pub fn strip(s: &str) -> Cow<'_, str> {
    if !s.contains('\x1b') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('\x1b') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        rest = &rest[escape_len(rest)..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// Cuts a styled string to `max` cells including `tail`, keeping the escapes
/// after the cut so styles still close.
pub fn truncate(s: &str, max: usize, tail: &str) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    let tail_w = width(tail);
    if tail_w > max {
        return String::new();
    }
    let limit = max - tail_w;
    let mut out = String::with_capacity(s.len());
    let mut w = 0;
    let mut cut = false;
    for p in pieces(s) {
        match p {
            Piece::Escape(e) => out.push_str(e),
            Piece::Text(..) if cut => {}
            Piece::Text(t, tw) => {
                if w + tw > limit {
                    cut = true;
                    out.push_str(tail);
                } else {
                    w += tw;
                    out.push_str(t);
                }
            }
        }
    }
    out
}

/// Drops the first `n` cells of plain text; a wide character cut in half becomes spaces.
pub fn drop_left(s: &str, n: usize) -> String {
    let mut out = String::new();
    let mut w = 0;
    for p in pieces(s) {
        let Piece::Text(t, tw) = p else { continue };
        if w >= n {
            out.push_str(t);
        } else if w + tw > n {
            out.push_str(&" ".repeat(w + tw - n));
        }
        w += tw;
    }
    out
}

pub fn spaces(n: usize) -> String {
    " ".repeat(n)
}

pub fn push_spaces(out: &mut String, mut n: usize) {
    const RUN: &str = "                                                                ";
    while n > RUN.len() {
        out.push_str(RUN);
        n -= RUN.len();
    }
    out.push_str(&RUN[..n]);
}

/// Appends `ellipsis(s, max)` and returns the cells it took.
pub fn push_ellipsis(out: &mut String, s: &str, max: usize) -> usize {
    // Plain ASCII, which most cells are, needs one pass and no string of its own.
    if is_plain_ascii(s) {
        if s.len() <= max {
            out.push_str(s);
            return s.len();
        }
        if max > 0 {
            out.push_str(&s[..max - 1]);
            out.push('…');
        }
        return max;
    }
    let cut = ellipsis(s, max);
    out.push_str(&cut);
    width(&cut)
}

/// Plain text cut to `max` cells, ending in … when shortened.
pub fn ellipsis(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    truncate(s, max, if max == 0 { "" } else { "…" })
}

/// Pads `s` on the right to `w` cells; longer text is left alone.
pub fn pad(s: &str, w: usize) -> String {
    let mut out = s.to_string();
    let have = width(s);
    if have < w {
        out.push_str(&spaces(w - have));
    }
    out
}

pub fn pad_left(s: &str, w: usize) -> String {
    let have = width(s);
    if have >= w {
        return s.to_string();
    }
    spaces(w - have) + s
}

/// Truncates or pads `s` to exactly `w` cells.
pub fn fit(s: &str, w: usize) -> String {
    let have = width(s);
    if have > w {
        return pad(&truncate(s, w, ""), w);
    }
    // One measurement and one allocation: every row of a two-column pane comes through here.
    let mut out = String::with_capacity(s.len() + (w - have));
    out.push_str(s);
    push_spaces(&mut out, w - have);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths() {
        assert_eq!(width("plain"), 5);
        assert_eq!(width("\x1b[1;38;5;205mhi\x1b[0m"), 2);
        assert_eq!(width("日本"), 4);
        assert_eq!(width("👩‍👩‍👧 x"), 4);
        assert_eq!(width("🇨🇦"), 2);
        assert_eq!(width("⚠️"), 2);
        assert_eq!(width("e\u{301}"), 1);
        // A kitty placeholder cell is one column whatever its diacritics.
        assert_eq!(width("\u{10EEEE}\u{305}\u{30D}\u{10EEEE}\u{305}\u{30E}"), 2);
        assert_eq!(width("\x1b_Gi=1;AAAA\x1b\\x\x1b]0;t\x07y"), 2);
    }

    #[test]
    fn run_counting_matches_piece_by_piece() {
        let atoms = [
            "a",
            "bc ",
            " ",
            "\x1b[31m",
            "\x1b[0m",
            "│",
            "─╭■",
            "\u{301}",
            "日",
            "\r\n",
            "\t",
            "👩‍👩‍👧",
            "\u{FE0F}",
            "1",
            "\u{20E3}",
            "\x1b",
            "\u{200D}",
        ];
        for a in atoms {
            for b in atoms {
                for c in atoms {
                    let s = format!("{a}{b}{c}{a}");
                    let want: usize = pieces(&s)
                        .map(|p| match p {
                            Piece::Escape(_) => 0,
                            Piece::Text(_, w) => w,
                        })
                        .sum();
                    assert_eq!(width(&s), want, "{s:?}");
                }
            }
        }
    }

    #[test]
    fn pushed_cells_match_the_string_forms() {
        for s in [
            "",
            "a",
            "abcdef",
            "日本語",
            "e\u{301}tude",
            "a\tb",
            "\x1b[1mabc\x1b[0m",
            "…x",
        ] {
            for max in 0..9 {
                let mut out = String::from("|");
                let w = push_ellipsis(&mut out, s, max);
                assert_eq!(out[1..], ellipsis(s, max), "{s:?} {max}");
                assert_eq!(w, width(&out[1..]), "{s:?} {max}");
            }
        }
        for n in [0, 1, 64, 65, 200] {
            let mut out = String::new();
            push_spaces(&mut out, n);
            assert_eq!(out, spaces(n));
        }
    }

    #[test]
    fn strips_and_truncates() {
        assert_eq!(
            strip("\x1b[1mbold\x1b[0m \x1b[38;2;1;2;3mx\x1b[0m"),
            "bold x"
        );
        assert_eq!(
            truncate("\x1b[1mabcdef\x1b[0m", 4, "…"),
            "\x1b[1mabc…\x1b[0m"
        );
        assert_eq!(truncate("日本語", 3, ""), "日");
        assert_eq!(fit("日本語", 3), "日 ");
        assert_eq!(ellipsis("abcdef", 4), "abc…");
        assert_eq!(
            (ellipsis("abc", 1), ellipsis("abc", 0)),
            ("…".into(), "".into())
        );
        assert_eq!(drop_left("a日b", 2), " b");
        assert_eq!(pad_left("7", 3), "  7");
    }
}
