//! Scanners for the few HTML and Markdown patterns GitHub bodies need. Each matches
//! what the regex in its doc comment matches, with ASCII classes and ASCII case folding,
//! but skips to candidates with `memchr` instead of stepping a regex engine over every byte.

use std::borrow::Cow;

use memchr::{memchr, memchr_iter};

/// `\s`: `[\t\n\v\f\r ]`.
#[inline]
pub fn is_space(c: u8) -> bool {
    c == b' ' || (b'\t'..=b'\r').contains(&c)
}

#[inline]
fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

pub fn skip_space(b: &[u8], mut i: usize) -> usize {
    while b.get(i).is_some_and(|&c| is_space(c)) {
        i += 1;
    }
    i
}

/// Whether `lit` sits at `i`, ignoring ASCII case.
#[inline]
pub fn at_fold(b: &[u8], i: usize, lit: &str) -> bool {
    b.get(i..i + lit.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(lit.as_bytes()))
}

/// The first case-insensitive `lit` at or after `from`; `lit` starts with `<` or `!`.
pub fn find_fold(b: &[u8], from: usize, lit: &str) -> Option<usize> {
    let first = lit.as_bytes()[0];
    memchr_iter(first, b.get(from..)?)
        .map(|i| from + i)
        .find(|&i| at_fold(b, i, lit))
}

/// The last case-insensitive `lit` in `b`.
pub fn rfind_fold(b: &[u8], lit: &str) -> Option<usize> {
    let first = lit.as_bytes()[0];
    memchr::memrchr2_iter(first, first.to_ascii_uppercase(), b).find(|&i| at_fold(b, i, lit))
}

/// The first `\bkey` at or after `from`, ignoring case.
pub fn find_word_key(b: &[u8], from: usize, key: &str) -> Option<usize> {
    next_key(b, from, b.len(), key)
}

/// One tag: `[start, end)` is all of it, `attrs..end - 1` what follows the name.
#[derive(Copy, Clone, Debug)]
pub struct Tag {
    pub start: usize,
    pub attrs: usize,
    pub end: usize,
    /// Which of the names asked for matched.
    pub name: usize,
}

/// The first `<name\b[^>]*>` at or after `from`; with `closers`, `</name...>` also matches.
pub fn find_tag(b: &[u8], from: usize, names: &[&str], closers: bool) -> Option<Tag> {
    let mut i = from;
    while i < b.len() {
        i += memchr(b'<', &b[i..])?;
        let mut at = i + 1;
        if closers && b.get(at) == Some(&b'/') {
            at += 1;
        }
        let hit = names
            .iter()
            .position(|n| at_fold(b, at, n) && b.get(at + n.len()).is_none_or(|&c| !is_word(c)));
        if let Some(name) = hit {
            let attrs = at + names[name].len();
            // No `>` from here on means no later tag either.
            let gt = attrs + memchr(b'>', &b[attrs..])?;
            return Some(Tag {
                start: i,
                attrs,
                end: gt + 1,
                name,
            });
        }
        i += 1;
    }
    None
}

/// An element with its content, which is `body..close`.
#[derive(Copy, Clone, Debug)]
pub struct Element {
    pub start: usize,
    pub attrs: usize,
    pub body: usize,
    pub close: usize,
    pub end: usize,
    pub name: usize,
}

/// `<(names)\b[^>]*>(.*?)</(names)>`: any of the names closes any other.
pub fn find_element(b: &[u8], from: usize, names: &[&str]) -> Option<Element> {
    let t = find_tag(b, from, names, false)?;
    // A later opening tag would only search a part of what this one searches.
    let close_at = memchr_iter(b'<', &b[t.end..])
        .map(|j| t.end + j)
        .filter(|&j| b.get(j + 1) == Some(&b'/'))
        .find_map(|j| {
            names.iter().find_map(|n| {
                let gt = j + 2 + n.len();
                (b.get(gt) == Some(&b'>') && at_fold(b, j + 2, n)).then_some((j, gt + 1))
            })
        });
    let (close, end) = close_at?;
    Some(Element {
        start: t.start,
        attrs: t.attrs,
        body: t.end,
        close,
        end,
        name: t.name,
    })
}

/// Start of the next `\bkey` at or after `i` that begins before `to`, ignoring case.
fn next_key(b: &[u8], i: usize, to: usize, key: &str) -> Option<usize> {
    let last = to.checked_sub(key.len())?;
    let first = key.as_bytes()[0];
    memchr::memchr2_iter(first, first.to_ascii_uppercase(), b.get(i..=last)?)
        .map(|at| i + at)
        .find(|&i| at_fold(b, i, key) && (i == 0 || !is_word(b[i - 1])))
}

/// Past `\s*=\s*` at `i`, staying before `to`.
fn after_equals(b: &[u8], i: usize, to: usize) -> Option<usize> {
    let j = skip_space(b, i);
    (j < to && b[j] == b'=').then(|| skip_space(b, j + 1))
}

#[inline]
fn is_quote(c: u8) -> bool {
    c == b'"' || c == b'\''
}

/// The value of `\bkey\s*=\s*["']([^"']*)["']` inside `from..to`, non-empty unless `empty`.
pub fn attr(b: &[u8], from: usize, to: usize, key: &str, empty: bool) -> Option<(usize, usize)> {
    let mut i = from;
    while let Some(at) = next_key(b, i, to, key) {
        if let Some(q) = after_equals(b, at + key.len(), to)
            && q < to
            && is_quote(b[q])
        {
            let start = q + 1;
            let end = start
                + b[start..to]
                    .iter()
                    .position(|&c| is_quote(c))
                    .unwrap_or(to - start);
            if end < to && (empty || end > start) {
                return Some((start, end));
            }
        }
        i = at + 1;
    }
    None
}

/// The digits of `\bwidth\s*=\s*["']?(\d+)` inside `from..to`.
pub fn width_attr(b: &[u8], from: usize, to: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while let Some(at) = next_key(b, i, to, "width") {
        if let Some(mut j) = after_equals(b, at + 5, to) {
            if j < to && is_quote(b[j]) {
                j += 1;
            }
            let mut end = j;
            while end < to && b[end].is_ascii_digit() {
                end += 1;
            }
            if end > j {
                return Some((j, end));
            }
        }
        i = at + 1;
    }
    None
}

/// `\bclass\s*=\s*["'][^"']*\bemoji\b` inside `from..to`.
pub fn has_emoji_class(b: &[u8], from: usize, to: usize) -> bool {
    let mut i = from;
    while let Some(at) = next_key(b, i, to, "class") {
        if let Some(q) = after_equals(b, at + 5, to)
            && q < to
            && is_quote(b[q])
        {
            let mut k = q + 1;
            while k + 5 <= to && !is_quote(b[k]) {
                if at_fold(b, k, "emoji")
                    && !is_word(b[k - 1])
                    && b.get(k + 5).is_none_or(|&c| !is_word(c))
                {
                    return true;
                }
                k += 1;
            }
        }
        i = at + 1;
    }
    false
}

/// A Markdown destination: `url..url_end`, and `end` past the `)`.
#[derive(Copy, Clone, Debug)]
pub struct Dest {
    pub url: usize,
    pub url_end: usize,
    pub end: usize,
}

/// Where the last `]` and end-of-URL searches landed, so hostile runs of `![`
/// don't rescan the rest of the body each time. Use one per body, moving forwards.
#[derive(Default)]
pub struct MdScan {
    bracket: Found,
    url_stop: Found,
}

/// A forward search's start and answer, which holds for any start in between.
#[derive(Default)]
pub struct Found {
    from: usize,
    at: Option<usize>,
}

impl Found {
    /// The first match at or after `from` (`b.len()` if none). `find` searches the
    /// tail it is given, and is not asked again while the last answer still holds.
    fn first(&mut self, b: &[u8], from: usize, find: impl Fn(&[u8]) -> Option<usize>) -> usize {
        if let Some(at) = self.at
            && (self.from..=at).contains(&from)
        {
            return at;
        }
        let at = find(&b[from..]).map_or(b.len(), |n| from + n);
        (self.from, self.at) = (from, Some(at));
        at
    }

    /// `first` as an `Option`, for a scanner that only moves forward. An opener that
    /// is never closed then costs one search of the text, not one per opener.
    pub fn next(
        &mut self,
        b: &[u8],
        from: usize,
        find: impl Fn(&[u8]) -> Option<usize>,
    ) -> Option<usize> {
        Some(self.first(b, from, find)).filter(|&at| at < b.len())
    }
}

fn dest_from(b: &[u8], url: usize, seen: &mut MdScan) -> Option<Dest> {
    let ends_url = |c: u8| c == b')' || c == b'>' || is_space(c);
    if url > b.len() {
        return None;
    }
    let mut i = seen
        .url_stop
        .first(b, url, |rest| rest.iter().position(|&c| ends_url(c)));
    if i == url {
        return None;
    }
    let url_end = i;
    if b.get(i) == Some(&b'>') {
        i += 1;
    }
    let title = skip_space(b, i);
    if title > i
        && b.get(title) == Some(&b'"')
        && let Some(q) = memchr(b'"', &b[title + 1..])
    {
        let paren = skip_space(b, title + 1 + q + 1);
        if b.get(paren) == Some(&b')') {
            return Some(Dest {
                url,
                url_end,
                end: paren + 1,
            });
        }
    }
    (b.get(title) == Some(&b')')).then_some(Dest {
        url,
        url_end,
        end: title + 1,
    })
}

/// `\s*<?([^)\s>]+)>?(?:\s+"[^"]*")?\s*\)`, starting just after the `(`.
pub fn dest(b: &[u8], from: usize, seen: &mut MdScan) -> Option<Dest> {
    let i = skip_space(b, from);
    if b.get(i) == Some(&b'<')
        && let Some(d) = dest_from(b, i + 1, &mut MdScan::default())
    {
        return Some(d);
    }
    dest_from(b, i, seen)
}

/// `!\[([^\]]*)\](dest)` at `i`: where the alt text ends, and the destination.
pub fn md_image_at(b: &[u8], i: usize, seen: &mut MdScan) -> Option<(usize, Dest)> {
    if b.get(i) != Some(&b'!') || b.get(i + 1) != Some(&b'[') {
        return None;
    }
    let close = seen.bracket.first(b, i + 2, |rest| memchr(b']', rest));
    if b.get(close + 1) != Some(&b'(') {
        return None;
    }
    Some((close, dest(b, close + 2, seen)?))
}

/// Builds the replaced string only once something matches.
#[derive(Default)]
pub struct Rewrite {
    out: String,
    kept: usize,
    changed: bool,
}

impl Rewrite {
    /// Drops `start..end` of `s` and returns where to write its replacement.
    pub fn replace(&mut self, s: &str, start: usize, end: usize) -> &mut String {
        if !self.changed {
            self.changed = true;
            self.out.reserve(s.len());
        }
        self.out.push_str(&s[self.kept..start]);
        self.kept = end;
        &mut self.out
    }

    pub fn finish<'a>(mut self, s: Cow<'a, str>) -> Cow<'a, str> {
        if !self.changed {
            return s;
        }
        self.out.push_str(&s[self.kept..]);
        Cow::Owned(self.out)
    }
}
