//! Unified diff parser and word-level LCS differ.

use std::path::Path;

use smol_str::SmolStr;

use crate::github::strip_controls;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Add,
    Del,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

/// Compact 16-byte syntax span (`u32` byte offsets + packed sRGB8 + style bitflags).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct HighlightSpan {
    pub start: u32,
    pub end: u32,
    pub rgba: [u8; 4],
    pub flags: u8, // bit 0 = bold, bit 1 = italic
}

impl HighlightSpan {
    pub const BOLD: u8 = 1;
    pub const ITALIC: u8 = 2;

    #[inline]
    pub fn bold(self) -> bool {
        (self.flags & Self::BOLD) != 0
    }

    #[inline]
    pub fn italic(self) -> bool {
        (self.flags & Self::ITALIC) != 0
    }
}

#[derive(Clone, Debug)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_no: u32,
    pub new_no: u32,
    pub text: SmolStr,
    pub emph: Box<[Span]>,
    pub spans: Box<[HighlightSpan]>,
}

#[derive(Clone, Debug)]
pub struct DiffHunk {
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub header: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Clone, Debug, Default)]
pub struct DiffFile {
    pub old_path: String,
    pub new_path: String,
    pub status: String, // "added", "deleted", "renamed", "modified"
    pub binary: bool,
    pub hunks: Vec<DiffHunk>,
    pub additions: usize,
    pub deletions: usize,
}

impl DiffFile {
    pub fn path(&self) -> &str {
        if !self.new_path.is_empty() {
            &self.new_path
        } else {
            &self.old_path
        }
    }

    pub fn line_count(&self) -> usize {
        self.hunks.iter().map(|h| h.lines.len()).sum()
    }

    pub fn status_letter(&self) -> &'static str {
        match self.status.as_str() {
            "added" => "A",
            "deleted" => "D",
            "renamed" => "R",
            _ => "M",
        }
    }

    pub fn is_generated(&self) -> bool {
        is_generated_path(self.path())
    }

    pub fn estimated_bytes(&self) -> usize {
        let mut total = std::mem::size_of::<Self>()
            + self.old_path.capacity()
            + self.new_path.capacity()
            + self.status.capacity()
            + self.hunks.capacity() * std::mem::size_of::<DiffHunk>();
        for h in &self.hunks {
            total += h.header.capacity() + h.lines.capacity() * std::mem::size_of::<DiffLine>();
            for l in &h.lines {
                total += l.text.len()
                    + l.emph.len() * std::mem::size_of::<Span>()
                    + l.spans.len() * std::mem::size_of::<HighlightSpan>();
            }
        }
        total
    }
}

pub fn patch_estimated_bytes(files: &[DiffFile]) -> usize {
    files.iter().map(DiffFile::estimated_bytes).sum()
}

pub fn is_generated_path(p: &str) -> bool {
    let base = Path::new(p)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(p);
    matches!(
        base,
        "package-lock.json"
            | "yarn.lock"
            | "pnpm-lock.yaml"
            | "go.sum"
            | "Cargo.lock"
            | "Gemfile.lock"
            | "poetry.lock"
            | "composer.lock"
            | "Package.resolved"
            | "bun.lockb"
            | "uv.lock"
    ) || base.ends_with(".min.js")
        || base.ends_with(".min.css")
        || base.ends_with(".pbxproj")
        || base.ends_with(".snap")
}

const TAB_WIDTH: usize = 4;

pub fn expand_tabs(s: &str) -> String {
    if !s.contains('\t') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 8);
    let mut col = 0;
    for ch in s.chars() {
        if ch == '\t' {
            let n = TAB_WIDTH - (col % TAB_WIDTH);
            for _ in 0..n {
                out.push(' ');
            }
            col += n;
        } else {
            out.push(ch);
            col += 1;
        }
    }
    out
}

/// True for C0 (tab aside), DEL and C1, which some terminals obey even as UTF-8 (`C2 80`-`C2 9F`).
fn has_control(line: &str) -> bool {
    let mut prev = 0;
    line.bytes().any(|b| {
        let hit =
            (b < 0x20 && b != b'\t') || b == 0x7f || (prev == 0xc2 && (0x80..=0x9f).contains(&b));
        prev = b;
        hit
    })
}

/// Parses `git diff` unified output. File headers are only recognized before a file's first hunk.
/// Streams line-by-line without copying the entire patch buffer (avoiding 30-50 MB peaks on large PRs).
pub fn parse_unified_diff(patch: &str) -> Vec<DiffFile> {
    let mut files: Vec<DiffFile> = Vec::new();
    let mut cur_file: Option<usize> = None;
    let mut cur_hunk: Option<usize> = None;
    let mut old_no = 0usize;
    let mut new_no = 0usize;
    let mut old_left = 0isize;
    let mut new_left = 0isize;

    for raw_piece in patch.split('\n') {
        let trimmed_cr = raw_piece.strip_suffix('\r').unwrap_or(raw_piece);
        let cleaned_owned;
        let raw_line: &str = if has_control(trimmed_cr) {
            // A carriage return inside a line would overwrite the start of its row.
            cleaned_owned = strip_controls(trimmed_cr).replace('\r', "");
            &cleaned_owned
        } else {
            trimmed_cr
        };
        if let Some(rest) = raw_line.strip_prefix("diff --git ") {
            let (old_p, new_p) = split_git_paths(rest);
            files.push(DiffFile {
                old_path: old_p,
                new_path: new_p,
                status: "modified".to_string(),
                binary: false,
                hunks: Vec::new(),
                additions: 0,
                deletions: 0,
            });
            cur_file = Some(files.len() - 1);
            cur_hunk = None;
            continue;
        }

        let Some(fi) = cur_file else {
            continue;
        };
        let f = &mut files[fi];

        if cur_hunk.is_none() {
            if raw_line.starts_with("new file mode") {
                f.status = "added".to_string();
                continue;
            }
            if raw_line.starts_with("deleted file mode") {
                f.status = "deleted".to_string();
                continue;
            }
            if let Some(p) = raw_line.strip_prefix("rename from ") {
                f.old_path = p.to_string();
                f.status = "renamed".to_string();
                continue;
            }
            if let Some(p) = raw_line.strip_prefix("rename to ") {
                f.new_path = p.to_string();
                f.status = "renamed".to_string();
                continue;
            }
            if raw_line.starts_with("Binary files ") || raw_line == "GIT binary patch" {
                f.binary = true;
                continue;
            }
            if let Some(p) = raw_line.strip_prefix("--- ") {
                f.old_path = dev_null_path(p, "a/");
                continue;
            }
            if let Some(p) = raw_line.strip_prefix("+++ ") {
                f.new_path = dev_null_path(p, "b/");
                continue;
            }
        }

        if raw_line.starts_with("@@") {
            if let Some(hk) = parse_hunk_header(raw_line) {
                old_no = hk.old_start;
                new_no = hk.new_start;
                old_left = hk.old_count as isize;
                new_left = hk.new_count as isize;
                f.hunks.push(hk);
                cur_hunk = Some(f.hunks.len() - 1);
            }
            continue;
        }

        if let Some(hi) = cur_hunk
            && (!raw_line.is_empty() || (old_left > 0 && new_left > 0))
        {
            let line = if raw_line.is_empty() { " " } else { raw_line };
            let mut chars = line.chars();
            let prefix = chars.next().unwrap_or(' ');
            let rest = chars.as_str();
            let text: SmolStr = if rest.is_empty() {
                SmolStr::new_static("")
            } else {
                SmolStr::from(expand_tabs(rest))
            };
            let h = &mut f.hunks[hi];
            match prefix {
                '+' => {
                    h.lines.push(DiffLine {
                        kind: DiffLineKind::Add,
                        old_no: 0,
                        new_no: new_no as u32,
                        text,
                        emph: Box::new([]),
                        spans: Box::new([]),
                    });
                    new_no += 1;
                    new_left -= 1;
                    f.additions += 1;
                }
                '-' => {
                    h.lines.push(DiffLine {
                        kind: DiffLineKind::Del,
                        old_no: old_no as u32,
                        new_no: 0,
                        text,
                        emph: Box::new([]),
                        spans: Box::new([]),
                    });
                    old_no += 1;
                    old_left -= 1;
                    f.deletions += 1;
                }
                ' ' => {
                    h.lines.push(DiffLine {
                        kind: DiffLineKind::Context,
                        old_no: old_no as u32,
                        new_no: new_no as u32,
                        text,
                        emph: Box::new([]),
                        spans: Box::new([]),
                    });
                    old_no += 1;
                    new_no += 1;
                    old_left -= 1;
                    new_left -= 1;
                }
                _ => {}
            }
        }
    }

    for f in &mut files {
        let run_word_diff = !f.is_generated() && f.line_count() <= 2500;
        for h in &mut f.hunks {
            h.lines.shrink_to_fit();
            if run_word_diff {
                pair_word_diffs(&mut h.lines);
            }
        }
        f.hunks.shrink_to_fit();
    }
    files.shrink_to_fit();
    files
}

fn split_git_paths(s: &str) -> (String, String) {
    if let Some(rest) = s.strip_prefix("a/") {
        for (i, _) in rest.match_indices(" b/") {
            let left = &rest[..i];
            let right = &rest[i + 3..];
            if left == right {
                return (left.to_string(), right.to_string());
            }
        }
        if let Some(i) = rest.find(" b/") {
            return (rest[..i].to_string(), rest[i + 3..].to_string());
        }
    }
    (s.to_string(), s.to_string())
}

fn dev_null_path(p: &str, prefix: &str) -> String {
    if p == "/dev/null" {
        String::new()
    } else {
        p.strip_prefix(prefix).unwrap_or(p).to_string()
    }
}

fn parse_hunk_header(l: &str) -> Option<DiffHunk> {
    let after_first = l.strip_prefix("@@")?;
    let end = after_first.find("@@")?;
    let fields: Vec<&str> = after_first[..end].split_whitespace().collect();
    if fields.len() < 2 {
        return None;
    }
    let (old_start, old_count) = parse_range(fields[0].strip_prefix('-').unwrap_or(fields[0]));
    let (new_start, new_count) = parse_range(fields[1].strip_prefix('+').unwrap_or(fields[1]));
    let header = after_first[end + 2..].trim().to_string();
    Some(DiffHunk {
        old_start,
        old_count,
        new_start,
        new_count,
        header,
        lines: Vec::new(),
    })
}

fn parse_range(s: &str) -> (usize, usize) {
    // u32, so adding to a made-up line number can't overflow.
    let num = |s: &str, or| s.parse::<u32>().map_or(or, |n| n as usize);
    match s.split_once(',') {
        Some((start, count)) => (num(start, 0), num(count, 1)),
        None => (num(s, 0), 1),
    }
}

fn pair_word_diffs(lines: &mut [DiffLine]) {
    let mut i = 0;
    while i < lines.len() {
        if lines[i].kind != DiffLineKind::Del {
            i += 1;
            continue;
        }
        let del_start = i;
        while i < lines.len() && lines[i].kind == DiffLineKind::Del {
            i += 1;
        }
        let add_start = i;
        while i < lines.len() && lines[i].kind == DiffLineKind::Add {
            i += 1;
        }
        let pairs = (add_start - del_start).min(i - add_start);
        for k in 0..pairs {
            let (ae, be) = word_diff(&lines[del_start + k].text, &lines[add_start + k].text);
            lines[del_start + k].emph = ae.into_boxed_slice();
            lines[add_start + k].emph = be.into_boxed_slice();
        }
    }
}

const MAX_LINE_DIFF_LENGTH: usize = 1000;
const MAX_WORD_TOKENS: usize = 400;

struct WordToken<'a> {
    text: &'a str,
    start: usize,
    end: usize,
}

fn tokenize_words(s: &str) -> Vec<WordToken<'_>> {
    let mut toks = Vec::new();
    let class = |c: char| -> u8 {
        if c == '_' || c.is_alphanumeric() {
            1
        } else if c.is_whitespace() {
            2
        } else {
            0
        }
    };
    let mut start = 0usize;
    let mut prev: Option<u8> = None;
    for (i, ch) in s.char_indices() {
        let c = class(ch);
        if i > start && (prev != Some(c) || c == 0) {
            toks.push(WordToken {
                text: &s[start..i],
                start,
                end: i,
            });
            start = i;
        }
        prev = Some(c);
    }
    if start < s.len() {
        toks.push(WordToken {
            text: &s[start..],
            start,
            end: s.len(),
        });
    }
    toks
}

/// Returns changed byte spans in `a` and `b`, or empty vecs when mostly different or too long.
pub fn word_diff(a: &str, b: &str) -> (Vec<Span>, Vec<Span>) {
    if a.len() > MAX_LINE_DIFF_LENGTH || b.len() > MAX_LINE_DIFF_LENGTH {
        return (Vec::new(), Vec::new());
    }
    let ta = tokenize_words(a);
    let tb = tokenize_words(b);
    if ta.len() > MAX_WORD_TOKENS || tb.len() > MAX_WORD_TOKENS {
        return (Vec::new(), Vec::new());
    }
    let n = ta.len();
    let m = tb.len();
    let mut keep_a = vec![false; n];
    let mut keep_b = vec![false; m];
    let mut common = 0usize;

    let mut mark_keep = |i: usize, j: usize| {
        keep_a[i] = true;
        keep_b[j] = true;
        if !ta[i].text.trim().is_empty() {
            common += ta[i].text.len();
        }
    };

    let mut pre = 0;
    while pre < n && pre < m && ta[pre].text == tb[pre].text {
        mark_keep(pre, pre);
        pre += 1;
    }
    let mut suf = 0;
    while suf < n - pre && suf < m - pre && ta[n - 1 - suf].text == tb[m - 1 - suf].text {
        mark_keep(n - 1 - suf, m - 1 - suf);
        suf += 1;
    }

    let ma = &ta[pre..n - suf];
    let mb = &tb[pre..m - suf];
    let mut dp = vec![vec![0usize; mb.len() + 1]; ma.len() + 1];
    for i in 1..=ma.len() {
        for j in 1..=mb.len() {
            if ma[i - 1].text == mb[j - 1].text {
                dp[i][j] = dp[i - 1][j - 1] + 1;
            } else {
                dp[i][j] = dp[i - 1][j].max(dp[i][j - 1]);
            }
        }
    }
    let (mut i, mut j) = (ma.len(), mb.len());
    while i > 0 && j > 0 {
        if ma[i - 1].text == mb[j - 1].text {
            mark_keep(pre + i - 1, pre + j - 1);
            i -= 1;
            j -= 1;
        } else if dp[i - 1][j] >= dp[i][j - 1] {
            i -= 1;
        } else {
            j -= 1;
        }
    }

    let non_space = |s: &str| -> usize { s.split_whitespace().map(str::len).sum() };
    let shorter = non_space(a).min(non_space(b));
    if shorter == 0 || common * 10 < shorter * 4 {
        return (Vec::new(), Vec::new());
    }
    (changed_spans(&ta, &keep_a), changed_spans(&tb, &keep_b))
}

fn changed_spans(toks: &[WordToken<'_>], keep: &[bool]) -> Vec<Span> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        if keep[i] {
            i += 1;
            continue;
        }
        let mut s = Span {
            start: toks[i].start as u32,
            end: toks[i].end as u32,
        };
        while i + 1 < toks.len() {
            if !keep[i + 1] {
                i += 1;
                s.end = toks[i].end as u32;
            } else if i + 2 < toks.len() && !keep[i + 2] && toks[i + 1].text.len() <= 2 {
                i += 2;
                s.end = toks[i].end as u32;
            } else {
                break;
            }
        }
        out.push(s);
        i += 1;
    }
    // Coalesce fragmented multi-island highlights on a short rewritten expression
    // (e.g. `delete(p.inflight, j.ID)` or `[j.ID] = res`) into one clean highlight run.
    if out.len() >= 2 {
        let first = out.first().unwrap().start;
        let last = out.last().unwrap().end;
        if last.saturating_sub(first) <= 36 {
            return vec![Span {
                start: first,
                end: last,
            }];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOCK_PATCH: &str = concat!(
        "diff --git a/internal/thing/thing.go b/internal/thing/thing.go\n",
        "index 1111111..2222222 100644\n",
        "--- a/internal/thing/thing.go\n",
        "+++ b/internal/thing/thing.go\n",
        "@@ -1,8 +1,9 @@\n",
        " package thing\n",
        "\n",
        " import (\n",
        "-\t\"errors\"\n",
        "+\t\"context\"\n",
        "+\t\"errors\"\n",
        " \t\"fmt\"\n",
        " )\n",
        "\n",
        " // Thing does the thing.\n",
        "@@ -38,8 +39,10 @@ type Thing struct {\n",
        "\n",
        " func NewThing(cfg Config) (*Thing, error) {\n",
        "-\tif cfg.Name == \"\" {\n",
        "-\t\treturn nil, errors.New(\"missing name\")\n",
        "+\tif cfg.Name == \"\" || cfg.Timeout <= 0 {\n",
        "+\t\treturn nil, fmt.Errorf(\"invalid config: %+v\", cfg)\n",
        " \t}\n",
        " \tt := &Thing{}\n",
        "+\tt.cfg = cfg\n",
        "+\tt.started = time.Now()\n",
        " \treturn t, nil\n",
        " }\n",
        "diff --git a/internal/thing/thing_test.go b/internal/thing/thing_test.go\n",
        "new file mode 100644\n",
        "--- /dev/null\n",
        "+++ b/internal/thing/thing_test.go\n",
        "@@ -0,0 +1,12 @@\n",
        "+package thing\n",
        "+\n",
        "+import \"testing\"\n",
        "+\n",
        "+func TestNewThing(t *testing.T) {\n",
        "+\tif _, err := NewThing(Config{}); err == nil {\n",
        "+\t\tt.Fatal(\"expected error\")\n",
        "+\t}\n",
        "+\tif _, err := NewThing(Config{Name: \"ok\", Timeout: 1}); err != nil {\n",
        "+\t\tt.Fatal(err)\n",
        "+\t}\n",
        "+}\n",
        "diff --git a/cmd/server/main.go b/cmd/server/main.go\n",
        "--- a/cmd/server/main.go\n",
        "+++ b/cmd/server/main.go\n",
        "@@ -10,3 +10,3 @@ func main() {\n",
        "-\tmux.HandleFunc(\"/things\", legacyThings)\n",
        "+\tmux.HandleFunc(\"/things\", withTimeout(things, 5*time.Second))\n",
        " }\n",
        "diff --git a/README.md b/README.md\n",
        "--- a/README.md\n",
        "+++ b/README.md\n",
        "@@ -1,2 +1,3 @@\n",
        " # thing\n",
        "+Now validates config.\n",
    );

    #[test]
    fn test_parse_unified_diff() {
        let files = parse_unified_diff(MOCK_PATCH);
        assert_eq!(files.len(), 4);

        let f = &files[0];
        assert_eq!(f.path(), "internal/thing/thing.go");
        assert_eq!(f.status, "modified");
        assert_eq!(f.hunks.len(), 2);
        assert_eq!((f.additions, f.deletions), (6, 3));

        let h = &f.hunks[1];
        let last = h.lines.last().unwrap();
        assert_eq!(&*last.text, "}");
        assert_eq!((last.old_no, last.new_no), (45, 48));
        for l in &h.lines {
            if l.new_no == 42 {
                assert_eq!(l.kind, DiffLineKind::Add);
            }
        }

        assert_eq!(files[1].status, "added");
        assert_eq!(files[1].old_path, "");
        assert_eq!(files[1].additions, 12);
        assert_eq!(
            &*files[1].hunks[0].lines[5].text,
            "    if _, err := NewThing(Config{}); err == nil {"
        );
    }

    #[test]
    fn test_parse_rename_and_delete() {
        let patch = concat!(
            "diff --git a/old.go b/new.go\nsimilarity index 90%\nrename from old.go\nrename to new.go\n",
            "diff --git a/gone.txt b/gone.txt\ndeleted file mode 100644\n--- a/gone.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n",
            "diff --git a/img.png b/img.png\nBinary files a/img.png and b/img.png differ\n"
        );
        let files = parse_unified_diff(patch);
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].status, "renamed");
        assert_eq!(files[0].old_path, "old.go");
        assert_eq!(files[0].new_path, "new.go");
        assert_eq!(files[1].status, "deleted");
        assert_eq!(files[1].path(), "gone.txt");
        assert_eq!(files[1].deletions, 1);
        assert!(files[2].binary);
    }

    #[test]
    fn test_word_diff() {
        let a = "\tmux.HandleFunc(\"/things\", legacyThings)";
        let b = "\tmux.HandleFunc(\"/things\", withTimeout(things, 5*time.Second))";
        let (as_spans, bs_spans) = word_diff(a, b);
        let got_a: Vec<&str> = as_spans
            .iter()
            .map(|s| &a[s.start as usize..s.end as usize])
            .collect();
        let got_b: Vec<&str> = bs_spans
            .iter()
            .map(|s| &b[s.start as usize..s.end as usize])
            .collect();
        assert_eq!(got_a, vec!["legacyThings"]);
        assert_eq!(got_b, vec!["withTimeout(things, 5*time.Second)"]);

        let (as2, bs2) = word_diff("return a + b", "log.Fatal(err)");
        assert!(as2.is_empty() && bs2.is_empty());
    }

    #[test]
    fn control_characters_never_reach_a_line() {
        let patch = "diff --git a/x\u{9b}2J b/x\u{9b}2J\n--- a/x\n+++ b/x\u{9b}2J\n@@ -1,1 +1,4 @@ fn\u{9d}\n-old\n+a\u{9b}2Jb\n+real\rfake\n+\tcafé ¢ £\u{a0}日本\r\n+e\x1b[31m\x7f\n";
        let files = parse_unified_diff(patch);
        let h = &files[0].hunks[0];
        let text: Vec<&str> = h.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(files[0].new_path, "x2J");
        assert!(!h.header.contains('\u{9d}'));
        let tab = &text[3];
        assert_eq!(text[..3], ["old", "a2Jb", "realfake"]);
        assert!(tab.ends_with("café ¢ £\u{a0}日本"), "{tab:?}");
        assert_eq!(text[4], "e[31m");
    }
}
