//! Zero-allocation, zero-DFA pure-Rust syntax highlighter for diff lines.
//!
//! Designed for instant PR diff highlighting with zero permanent heap overhead
//! (replacing `syntect` + `fancy-regex`, which accumulated 150+ MB of compiled
//! regex engines across languages). Carries multi-line state (nested block
//! comments, triple/raw/template strings, HTML comments, Markdown code fences)
//! independently along the old and new sides of each diff file.

use std::path::Path;
use std::sync::Arc;

use crate::diffparse::{DiffFile, DiffHunk, DiffLineKind, HighlightSpan};
use crate::par;
use crate::shared::Slice;

const MAX_HIGHLIGHT_LINE_BYTES: usize = 2048;
/// Smaller diffs highlight on the calling thread.
const PARALLEL_HIGHLIGHT_LINES: usize = 2000;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Lang {
    Rust,
    Swift,
    TsJs,
    Python,
    Go,
    CLike,
    Ruby,
    Shell,
    Json,
    Yaml,
    Toml,
    Markup,
    Css,
    Sql,
    Markdown,
    Plain,
}

impl Lang {
    fn from_path(path: &str) -> Self {
        let p = Path::new(path);
        let base = p.file_name().and_then(|s| s.to_str()).unwrap_or(path);
        let lower_base = base.to_ascii_lowercase();
        if matches!(
            lower_base.as_str(),
            "dockerfile"
                | "makefile"
                | "gnumakefile"
                | "justfile"
                | ".bashrc"
                | ".zshrc"
                | ".profile"
        ) || lower_base.starts_with("dockerfile.")
        {
            return Lang::Shell;
        }
        if matches!(
            lower_base.as_str(),
            "podfile" | "gemfile" | "rakefile" | "fastfile"
        ) {
            return Lang::Ruby;
        }
        if matches!(lower_base.as_str(), "cmakelists.txt") {
            return Lang::Shell;
        }
        let ext = p
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        Self::from_token(&ext)
    }

    fn from_token(tok: &str) -> Self {
        match tok {
            "rs" | "rust" => Lang::Rust,
            "swift" => Lang::Swift,
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" | "typescript"
            | "javascript" => Lang::TsJs,
            "py" | "pyi" | "pyw" | "python" => Lang::Python,
            "go" | "golang" => Lang::Go,
            "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" | "m" | "mm" | "metal"
            | "java" | "kt" | "kts" | "cs" | "zig" | "proto" | "glsl" | "wgsl" | "objc" => {
                Lang::CLike
            }
            "rb" | "ruby" | "gemspec" => Lang::Ruby,
            "sh" | "bash" | "zsh" | "fish" | "mk" | "shell" | "env" => Lang::Shell,
            "json" | "jsonc" | "json5" | "jsonl" => Lang::Json,
            "yml" | "yaml" => Lang::Yaml,
            "toml" | "ini" | "cfg" | "conf" => Lang::Toml,
            "html" | "htm" | "xml" | "svg" | "plist" | "xib" | "storyboard" | "entitlements"
            | "xhtml" => Lang::Markup,
            "css" | "scss" | "sass" | "less" => Lang::Css,
            "sql" => Lang::Sql,
            "md" | "markdown" | "mdx" => Lang::Markdown,
            _ => Lang::Plain,
        }
    }

    fn supports_c_comments(self) -> bool {
        matches!(
            self,
            Lang::Rust | Lang::Swift | Lang::TsJs | Lang::Go | Lang::CLike | Lang::Json | Lang::Css
        )
    }

    fn supports_nested_block_comments(self) -> bool {
        matches!(self, Lang::Rust | Lang::Swift)
    }

    fn supports_hash_comments(self) -> bool {
        matches!(
            self,
            Lang::Python | Lang::Ruby | Lang::Shell | Lang::Yaml | Lang::Toml
        )
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum TokKind {
    Keyword,
    Type,
    String,
    Comment,
    Number,
    Function,
    Attribute,
    Property,
    Constant,
    Tag,
}

/// Token colors as straight sRGB8 + alpha.
#[derive(Copy, Clone)]
pub struct Palette {
    pub keyword: [u8; 4],
    pub ty: [u8; 4],
    pub string: [u8; 4],
    pub comment: [u8; 4],
    pub number: [u8; 4],
    pub function: [u8; 4],
    pub attribute: [u8; 4],
    pub property: [u8; 4],
    pub constant: [u8; 4],
    pub tag: [u8; 4],
}

impl Palette {
    /// The desktop app's soft token colors; comments take the theme's own faint color.
    pub fn soft(is_dark: bool, comment: [u8; 4]) -> Self {
        if is_dark {
            Palette {
                keyword: [198, 152, 238, 255], // soft violet
                ty: [236, 198, 128, 255],      // warm gold
                string: [158, 210, 146, 255],  // fresh sage green
                comment,
                number: [232, 162, 122, 255],    // warm peach/amber
                function: [130, 186, 242, 255],  // clear sky blue
                attribute: [122, 206, 204, 255], // crisp teal
                property: [148, 204, 224, 255],  // soft ice cyan
                constant: [232, 158, 134, 255],  // warm coral
                tag: [234, 138, 152, 255],       // rose tag
            }
        } else {
            Palette {
                keyword: [136, 57, 186, 255], // deep plum
                ty: [164, 102, 16, 255],      // warm ochre
                string: [44, 126, 56, 255],   // forest green
                comment,
                number: [182, 84, 28, 255],     // burnt orange
                function: [28, 102, 188, 255],  // crisp cobalt
                attribute: [22, 122, 128, 255], // deep teal
                property: [36, 108, 142, 255],  // slate cyan
                constant: [176, 74, 46, 255],   // rust coral
                tag: [186, 48, 72, 255],        // crimson tag
            }
        }
    }
}

impl Palette {
    #[inline]
    fn style(self, kind: TokKind) -> ([u8; 4], u8) {
        match kind {
            TokKind::Keyword => (self.keyword, 0),
            TokKind::Type => (self.ty, 0),
            TokKind::String => (self.string, 0),
            TokKind::Comment => (self.comment, HighlightSpan::ITALIC),
            TokKind::Number => (self.number, 0),
            TokKind::Function => (self.function, 0),
            TokKind::Attribute => (self.attribute, 0),
            TokKind::Property => (self.property, 0),
            TokKind::Constant => (self.constant, 0),
            TokKind::Tag => (self.tag, 0),
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum LineState {
    Normal,
    BlockComment(u8),
    HtmlComment,
    TripleString(u8), // b'"' or b'\''
    BacktickString,
    RustRawString(u8), // number of `#` delimiters
    MdFence(Lang),
}

struct SpanBuilder {
    /// The spans of every line since the last `attach`.
    out: Vec<HighlightSpan>,
    /// Where the current line's spans start in `out`.
    line: usize,
    pal: Palette,
}

impl SpanBuilder {
    fn new(pal: Palette) -> Self {
        Self {
            out: Vec::new(),
            line: 0,
            pal,
        }
    }

    #[inline]
    fn push(&mut self, line: &str, start: usize, end: usize, kind: TokKind) {
        if end <= start || end > line.len() {
            return;
        }
        // Skip pure ASCII whitespace spans to keep span slices compact.
        if line.as_bytes()[start..end]
            .iter()
            .all(|b| b.is_ascii_whitespace())
        {
            return;
        }
        let (rgba, flags) = self.pal.style(kind);
        let s = start as u32;
        let e = end as u32;
        if let Some(prev) = self.out[self.line..].last_mut()
            && prev.end == s
            && prev.rgba == rgba
            && prev.flags == flags
        {
            prev.end = e;
        } else {
            self.out.push(HighlightSpan {
                start: s,
                end: e,
                rgba,
                flags,
            });
        }
    }

    /// The line's spans, pointing into a buffer that `attach` hands over.
    fn finish(&mut self) -> Slice<HighlightSpan> {
        let spans = Slice::pending(self.line, self.out.len() - self.line);
        self.line = self.out.len();
        spans
    }

    fn discard(&mut self) {
        self.out.truncate(self.line);
    }

    /// Gives the lines finished since the last call their one shared buffer.
    fn attach<'a>(&mut self, spans: impl Iterator<Item = &'a mut Slice<HighlightSpan>>) {
        if !self.out.is_empty() {
            let buf = Arc::new(self.out.to_vec());
            spans.for_each(|s| s.attach(&buf));
        }
        self.out.clear();
        self.line = 0;
    }
}

#[inline]
fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

#[inline]
fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[inline]
fn is_keyword(lang: Lang, w: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            w,
            "as" | "async"
                | "await"
                | "break"
                | "const"
                | "continue"
                | "crate"
                | "dyn"
                | "else"
                | "enum"
                | "extern"
                | "fn"
                | "for"
                | "if"
                | "impl"
                | "in"
                | "let"
                | "loop"
                | "match"
                | "mod"
                | "move"
                | "mut"
                | "pub"
                | "ref"
                | "return"
                | "self"
                | "Self"
                | "static"
                | "struct"
                | "super"
                | "trait"
                | "type"
                | "unsafe"
                | "use"
                | "where"
                | "while"
        ),
        Lang::Swift => matches!(
            w,
            "actor"
                | "any"
                | "as"
                | "associatedtype"
                | "async"
                | "await"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "continue"
                | "default"
                | "defer"
                | "deinit"
                | "do"
                | "else"
                | "enum"
                | "extension"
                | "fallthrough"
                | "fileprivate"
                | "final"
                | "for"
                | "func"
                | "get"
                | "guard"
                | "if"
                | "import"
                | "in"
                | "init"
                | "inout"
                | "internal"
                | "is"
                | "lazy"
                | "let"
                | "mutating"
                | "nonisolated"
                | "open"
                | "operator"
                | "override"
                | "private"
                | "protocol"
                | "public"
                | "repeat"
                | "required"
                | "rethrows"
                | "return"
                | "self"
                | "Self"
                | "set"
                | "some"
                | "static"
                | "struct"
                | "subscript"
                | "super"
                | "switch"
                | "throw"
                | "throws"
                | "try"
                | "typealias"
                | "unowned"
                | "var"
                | "weak"
                | "where"
                | "while"
        ),
        Lang::TsJs => matches!(
            w,
            "abstract"
                | "as"
                | "async"
                | "await"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "continue"
                | "debugger"
                | "declare"
                | "default"
                | "delete"
                | "do"
                | "else"
                | "enum"
                | "export"
                | "extends"
                | "finally"
                | "for"
                | "from"
                | "function"
                | "get"
                | "if"
                | "implements"
                | "import"
                | "in"
                | "instanceof"
                | "interface"
                | "is"
                | "keyof"
                | "let"
                | "namespace"
                | "new"
                | "of"
                | "override"
                | "private"
                | "protected"
                | "public"
                | "readonly"
                | "return"
                | "satisfies"
                | "set"
                | "static"
                | "super"
                | "switch"
                | "this"
                | "throw"
                | "try"
                | "type"
                | "typeof"
                | "var"
                | "void"
                | "while"
                | "with"
                | "yield"
        ),
        Lang::Python => matches!(
            w,
            "and"
                | "as"
                | "assert"
                | "async"
                | "await"
                | "break"
                | "case"
                | "class"
                | "continue"
                | "def"
                | "del"
                | "elif"
                | "else"
                | "except"
                | "finally"
                | "for"
                | "from"
                | "global"
                | "if"
                | "import"
                | "in"
                | "is"
                | "lambda"
                | "match"
                | "nonlocal"
                | "not"
                | "or"
                | "pass"
                | "raise"
                | "return"
                | "self"
                | "try"
                | "while"
                | "with"
                | "yield"
        ),
        Lang::Go => matches!(
            w,
            "break"
                | "case"
                | "chan"
                | "const"
                | "continue"
                | "default"
                | "defer"
                | "else"
                | "fallthrough"
                | "for"
                | "func"
                | "go"
                | "goto"
                | "if"
                | "import"
                | "interface"
                | "map"
                | "package"
                | "range"
                | "return"
                | "select"
                | "struct"
                | "switch"
                | "type"
                | "var"
        ),
        Lang::CLike => matches!(
            w,
            "abstract"
                | "auto"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "constexpr"
                | "continue"
                | "default"
                | "defer"
                | "delete"
                | "do"
                | "else"
                | "enum"
                | "explicit"
                | "export"
                | "extends"
                | "extern"
                | "final"
                | "finally"
                | "fn"
                | "for"
                | "friend"
                | "fun"
                | "goto"
                | "if"
                | "implements"
                | "import"
                | "in"
                | "inline"
                | "interface"
                | "internal"
                | "kernel"
                | "message"
                | "namespace"
                | "new"
                | "noexcept"
                | "operator"
                | "optional"
                | "override"
                | "package"
                | "private"
                | "protected"
                | "pub"
                | "public"
                | "register"
                | "repeated"
                | "return"
                | "sealed"
                | "service"
                | "sizeof"
                | "static"
                | "struct"
                | "super"
                | "switch"
                | "syntax"
                | "template"
                | "this"
                | "throw"
                | "throws"
                | "try"
                | "typedef"
                | "typename"
                | "union"
                | "using"
                | "val"
                | "var"
                | "vertex"
                | "fragment"
                | "virtual"
                | "volatile"
                | "when"
                | "while"
        ),
        Lang::Ruby => matches!(
            w,
            "alias"
                | "and"
                | "begin"
                | "break"
                | "case"
                | "class"
                | "def"
                | "do"
                | "else"
                | "elsif"
                | "end"
                | "ensure"
                | "for"
                | "if"
                | "in"
                | "module"
                | "next"
                | "not"
                | "or"
                | "redo"
                | "rescue"
                | "retry"
                | "return"
                | "self"
                | "super"
                | "then"
                | "undef"
                | "unless"
                | "until"
                | "when"
                | "while"
                | "yield"
                | "require"
                | "require_relative"
                | "include"
                | "extend"
                | "attr_reader"
                | "attr_writer"
                | "attr_accessor"
        ),
        Lang::Shell => matches!(
            w,
            "if" | "then"
                | "else"
                | "elif"
                | "fi"
                | "for"
                | "in"
                | "do"
                | "done"
                | "while"
                | "until"
                | "case"
                | "esac"
                | "function"
                | "return"
                | "exit"
                | "export"
                | "local"
                | "readonly"
                | "set"
                | "unset"
                | "shift"
                | "source"
                | "trap"
                | "FROM"
                | "RUN"
                | "CMD"
                | "COPY"
                | "ADD"
                | "ENV"
                | "ARG"
                | "WORKDIR"
                | "EXPOSE"
                | "ENTRYPOINT"
                | "USER"
                | "LABEL"
        ),
        Lang::Sql => {
            let up = w.to_ascii_uppercase();
            matches!(
                up.as_str(),
                "SELECT"
                    | "FROM"
                    | "WHERE"
                    | "JOIN"
                    | "LEFT"
                    | "RIGHT"
                    | "INNER"
                    | "OUTER"
                    | "ON"
                    | "AS"
                    | "AND"
                    | "OR"
                    | "NOT"
                    | "IN"
                    | "IS"
                    | "NULL"
                    | "INSERT"
                    | "INTO"
                    | "VALUES"
                    | "UPDATE"
                    | "SET"
                    | "DELETE"
                    | "CREATE"
                    | "ALTER"
                    | "DROP"
                    | "TABLE"
                    | "INDEX"
                    | "VIEW"
                    | "ORDER"
                    | "BY"
                    | "GROUP"
                    | "HAVING"
                    | "LIMIT"
                    | "OFFSET"
                    | "DISTINCT"
                    | "UNION"
                    | "CASE"
                    | "WHEN"
                    | "THEN"
                    | "ELSE"
                    | "END"
                    | "PRIMARY"
                    | "KEY"
                    | "FOREIGN"
                    | "REFERENCES"
                    | "DEFAULT"
                    | "CONSTRAINT"
                    | "WITH"
                    | "RETURNING"
                    | "BEGIN"
                    | "COMMIT"
                    | "ROLLBACK"
            )
        }
        _ => false,
    }
}

#[inline]
fn is_builtin_type(lang: Lang, w: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            w,
            "bool"
                | "char"
                | "str"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "f32"
                | "f64"
        ),
        Lang::Go => matches!(
            w,
            "any"
                | "bool"
                | "byte"
                | "comparable"
                | "error"
                | "float32"
                | "float64"
                | "int"
                | "int8"
                | "int16"
                | "int32"
                | "int64"
                | "rune"
                | "string"
                | "uint"
                | "uint8"
                | "uint16"
                | "uint32"
                | "uint64"
                | "uintptr"
        ),
        Lang::TsJs => matches!(
            w,
            "any"
                | "bigint"
                | "boolean"
                | "never"
                | "number"
                | "object"
                | "string"
                | "symbol"
                | "unknown"
        ),
        Lang::Python => matches!(
            w,
            "bool" | "bytes" | "dict" | "float" | "int" | "list" | "set" | "str" | "tuple"
        ),
        Lang::CLike => matches!(
            w,
            "bool"
                | "byte"
                | "char"
                | "double"
                | "float"
                | "int"
                | "long"
                | "short"
                | "signed"
                | "size_t"
                | "uint8_t"
                | "uint16_t"
                | "uint32_t"
                | "uint64_t"
                | "int8_t"
                | "int16_t"
                | "int32_t"
                | "int64_t"
                | "unsigned"
                | "void"
                | "float2"
                | "float3"
                | "float4"
                | "half"
                | "half4"
                | "uint"
                | "ushort"
                | "BOOL"
                | "NSInteger"
                | "NSUInteger"
                | "CGFloat"
                | "id"
                | "instancetype"
        ),
        _ => false,
    }
}

#[inline]
fn is_constant(lang: Lang, w: &str) -> bool {
    match lang {
        Lang::Rust => matches!(w, "true" | "false" | "Some" | "None" | "Ok" | "Err"),
        Lang::Swift => matches!(w, "true" | "false" | "nil"),
        Lang::TsJs => matches!(
            w,
            "true" | "false" | "null" | "undefined" | "NaN" | "Infinity"
        ),
        Lang::Python => matches!(w, "True" | "False" | "None"),
        Lang::Go => matches!(w, "true" | "false" | "nil" | "iota"),
        Lang::CLike => matches!(
            w,
            "true" | "false" | "null" | "nullptr" | "NULL" | "YES" | "NO" | "nil"
        ),
        Lang::Ruby => matches!(w, "true" | "false" | "nil"),
        Lang::Json | Lang::Yaml | Lang::Toml => matches!(w, "true" | "false" | "null" | "nil"),
        Lang::Sql => matches!(w.to_ascii_uppercase().as_str(), "TRUE" | "FALSE" | "NULL"),
        _ => false,
    }
}

#[inline]
fn is_screaming_const(w: &str) -> bool {
    w.len() >= 2
        && w.bytes().any(|b| b.is_ascii_uppercase())
        && w.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

#[inline]
fn is_pascal_type(w: &str) -> bool {
    let bytes = w.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_uppercase()
        && bytes[1..].iter().any(|b| b.is_ascii_lowercase())
}

fn scan_number(b: &[u8], start: usize) -> usize {
    let mut i = start;
    if i + 1 < b.len()
        && b[i] == b'0'
        && matches!(b[i + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
    {
        i += 2;
        while i < b.len() && (b[i].is_ascii_hexdigit() || b[i] == b'_') {
            i += 1;
        }
    } else {
        while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
            i += 1;
        }
        if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
            i += 1;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                i += 1;
            }
        }
        if i < b.len() && matches!(b[i], b'e' | b'E') {
            let mut j = i + 1;
            if j < b.len() && matches!(b[j], b'+' | b'-') {
                j += 1;
            }
            if j < b.len() && b[j].is_ascii_digit() {
                i = j;
                while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                    i += 1;
                }
            }
        }
    }
    // Optional numeric suffix (e.g., `u32`, `f64`, `usize`, `px`, `em`, `ms`, `L`)
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'%') {
        i += 1;
    }
    i
}

fn scan_quoted(line: &str, start: usize, quote: u8, escape: bool) -> usize {
    let b = line.as_bytes();
    let mut i = start + 1;
    while i < b.len() {
        if escape && b[i] == b'\\' && i + 1 < b.len() {
            let next_len = line[i + 1..].chars().next().map_or(1, char::len_utf8);
            i += 1 + next_len;
            continue;
        }
        if b[i] == quote {
            return i + 1;
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
    b.len()
}

fn rust_raw_string_start(b: &[u8], start: usize) -> Option<(usize, u8)> {
    // Matches r"...", r#"..."#, br"...", br#"..."#
    let mut i = start;
    if i < b.len() && b[i] == b'b' {
        i += 1;
    }
    if i >= b.len() || b[i] != b'r' {
        return None;
    }
    i += 1;
    let mut hashes: u8 = 0;
    while i < b.len() && b[i] == b'#' && hashes < 16 {
        hashes += 1;
        i += 1;
    }
    if i < b.len() && b[i] == b'"' {
        Some((i + 1, hashes))
    } else {
        None
    }
}

fn find_rust_raw_end(b: &[u8], mut i: usize, hashes: u8) -> Option<usize> {
    while i < b.len() {
        if b[i] == b'"' {
            let mut h = 0u8;
            let mut j = i + 1;
            while h < hashes && j < b.len() && b[j] == b'#' {
                h += 1;
                j += 1;
            }
            if h == hashes {
                return Some(j);
            }
        }
        i += 1;
    }
    None
}

fn highlight_markdown_line(line: &str, state: &mut LineState, pal: Palette, sb: &mut SpanBuilder) {
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed
        .strip_prefix("```")
        .or_else(|| trimmed.strip_prefix("~~~"))
    {
        sb.push(line, 0, line.len(), TokKind::Comment);
        if matches!(*state, LineState::MdFence(_)) {
            *state = LineState::Normal;
        } else {
            let lang_tok = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            *state = LineState::MdFence(Lang::from_token(&lang_tok));
        }
        return;
    }
    if let LineState::MdFence(inner_lang) = *state {
        if inner_lang == Lang::Plain || inner_lang == Lang::Markdown {
            sb.push(line, 0, line.len(), TokKind::String);
            return;
        }
        let mut inner_state = LineState::Normal;
        return highlight_code_line(line, inner_lang, &mut inner_state, pal, sb);
    }

    let b = line.as_bytes();
    let indent = line.len() - trimmed.len();
    if trimmed.starts_with('#') {
        sb.push(line, indent, line.len(), TokKind::Keyword);
        return;
    }
    if trimmed.starts_with('>') {
        sb.push(line, indent, line.len(), TokKind::Comment);
        return;
    }

    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'`' => {
                let start = i;
                i += 1;
                while i < b.len() && b[i] != b'`' {
                    i += 1;
                }
                if i < b.len() {
                    i += 1;
                }
                sb.push(line, start, i, TokKind::String);
            }
            b'[' => {
                let start = i;
                if let Some(rel_close) = line[i + 1..].find("](") {
                    let close_br = i + 1 + rel_close;
                    sb.push(line, start, close_br + 1, TokKind::Function);
                    let url_start = close_br + 1;
                    if let Some(rel_paren) = line[url_start + 1..].find(')') {
                        let url_end = url_start + 1 + rel_paren + 1;
                        sb.push(line, url_start, url_end, TokKind::Attribute);
                        i = url_end;
                        continue;
                    }
                }
                i += 1;
            }
            b'*' | b'_' if i + 1 < b.len() && b[i + 1] == b[i] => {
                let marker = b[i];
                let start = i;
                let mut j = i + 2;
                let mut found = None;
                while j + 1 < b.len() {
                    if b[j] == marker && b[j + 1] == marker {
                        found = Some(j + 2);
                        break;
                    }
                    j += 1;
                }
                if let Some(end) = found {
                    sb.push(line, start, end, TokKind::Type);
                    i = end;
                } else {
                    i += 2;
                }
            }
            _ => {
                i += line[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }
}

fn highlight_markup_line(line: &str, state: &mut LineState, sb: &mut SpanBuilder) {
    let b = line.as_bytes();
    let mut i = 0;

    if *state == LineState::HtmlComment {
        if let Some(rel) = line.find("-->") {
            let end = rel + 3;
            sb.push(line, 0, end, TokKind::Comment);
            *state = LineState::Normal;
            i = end;
        } else {
            sb.push(line, 0, line.len(), TokKind::Comment);
            return;
        }
    }

    while i < b.len() {
        if b[i..].starts_with(b"<!--") {
            let start = i;
            if let Some(rel) = line[i + 4..].find("-->") {
                let end = i + 4 + rel + 3;
                sb.push(line, start, end, TokKind::Comment);
                i = end;
            } else {
                sb.push(line, start, line.len(), TokKind::Comment);
                *state = LineState::HtmlComment;
                return;
            }
            continue;
        }
        if b[i] == b'<' {
            let mut j = i + 1;
            if j < b.len() && matches!(b[j], b'/' | b'!' | b'?') {
                j += 1;
            }
            let name_start = j;
            while j < b.len()
                && (b[j].is_ascii_alphanumeric() || matches!(b[j], b'-' | b'_' | b':'))
            {
                j += 1;
            }
            if j > name_start {
                sb.push(line, name_start, j, TokKind::Tag);
                i = j;
                // Scan attributes inside tag until `>`
                while i < b.len() && b[i] != b'>' {
                    if b[i] == b'"' || b[i] == b'\'' {
                        let q = b[i];
                        let s = i;
                        i = scan_quoted(line, i, q, false);
                        sb.push(line, s, i, TokKind::String);
                    } else if is_ident_start(b[i]) {
                        let s = i;
                        while i < b.len()
                            && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'-' | b'_' | b':'))
                        {
                            i += 1;
                        }
                        sb.push(line, s, i, TokKind::Property);
                    } else {
                        i += line[i..].chars().next().map_or(1, char::len_utf8);
                    }
                }
                if i < b.len() {
                    i += 1;
                }
                continue;
            }
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
}

fn highlight_yaml_toml_line(line: &str, lang: Lang, sb: &mut SpanBuilder) {
    let b = line.as_bytes();
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    if trimmed.is_empty() {
        return;
    }
    if trimmed.starts_with('#') {
        sb.push(line, indent, line.len(), TokKind::Comment);
        return;
    }
    if lang == Lang::Toml
        && trimmed.starts_with('[')
        && let Some(rel) = trimmed.find(']')
    {
        sb.push(line, indent, indent + rel + 1, TokKind::Keyword);
        let rest_start = indent + rel + 1;
        if let Some(hash) = line[rest_start..].find('#') {
            sb.push(line, rest_start + hash, line.len(), TokKind::Comment);
        }
        return;
    }

    let mut i = indent;
    if lang == Lang::Yaml && b.get(i) == Some(&b'-') && b.get(i + 1) == Some(&b' ') {
        i += 2;
        while i < b.len() && b[i] == b' ' {
            i += 1;
        }
    }

    // Check for `key:` (YAML) or `key =` (TOML)
    let sep = if lang == Lang::Yaml { b':' } else { b'=' };
    let key_start = i;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'-' | b'.' | b'/'))
    {
        i += 1;
    }
    let key_end = i;
    while i < b.len() && b[i] == b' ' {
        i += 1;
    }
    if key_end > key_start
        && i < b.len()
        && b[i] == sep
        && (lang == Lang::Toml || i + 1 == b.len() || b[i + 1].is_ascii_whitespace())
    {
        sb.push(line, key_start, key_end, TokKind::Property);
        i += 1;
    } else {
        i = indent;
    }

    // Highlight value portion
    while i < b.len() {
        match b[i] {
            b'#' => {
                sb.push(line, i, line.len(), TokKind::Comment);
                break;
            }
            b'"' | b'\'' => {
                let q = b[i];
                let s = i;
                i = scan_quoted(line, i, q, q == b'"');
                sb.push(line, s, i, TokKind::String);
            }
            c if c.is_ascii_digit()
                || (c == b'-' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) =>
            {
                let s = i;
                if b[i] == b'-' {
                    i += 1;
                }
                i = scan_number(b, i);
                sb.push(line, s, i, TokKind::Number);
            }
            c if is_ident_start(c) => {
                let s = i;
                while i < b.len() && (is_ident_cont(b[i]) || b[i] == b'-') {
                    i += 1;
                }
                let word = &line[s..i];
                if is_constant(lang, word) {
                    sb.push(line, s, i, TokKind::Constant);
                }
            }
            _ => {
                i += line[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }
}

/// Appends the line's spans to `sb`, which holds none yet.
fn highlight_code_line(
    line: &str,
    lang: Lang,
    state: &mut LineState,
    pal: Palette,
    sb: &mut SpanBuilder,
) {
    if lang == Lang::Plain {
        return;
    }
    if lang == Lang::Markdown {
        return highlight_markdown_line(line, state, pal, sb);
    }
    if lang == Lang::Markup {
        return highlight_markup_line(line, state, sb);
    }
    if matches!(lang, Lang::Yaml | Lang::Toml) {
        return highlight_yaml_toml_line(line, lang, sb);
    }

    let b = line.as_bytes();
    let mut i = 0;

    // Continue multi-line state from previous line.
    match *state {
        LineState::BlockComment(mut depth) => {
            let start = 0;
            let nested = lang.supports_nested_block_comments();
            while i + 1 < b.len() {
                if nested && b[i] == b'/' && b[i + 1] == b'*' {
                    depth = depth.saturating_add(1);
                    i += 2;
                } else if b[i] == b'*' && b[i + 1] == b'/' {
                    depth = depth.saturating_sub(1);
                    i += 2;
                    if depth == 0 {
                        *state = LineState::Normal;
                        sb.push(line, start, i, TokKind::Comment);
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            if *state != LineState::Normal {
                *state = LineState::BlockComment(depth);
                sb.push(line, start, line.len(), TokKind::Comment);
                return;
            }
        }
        LineState::TripleString(q) => {
            let pat = [q, q, q];
            let mut found = None;
            let mut j = 0;
            while j + 2 < b.len() {
                if b[j] == b'\\' && j + 1 < b.len() {
                    let next_len = line[j + 1..].chars().next().map_or(1, char::len_utf8);
                    j += 1 + next_len;
                    continue;
                }
                if b[j..j + 3] == pat {
                    found = Some(j + 3);
                    break;
                }
                j += line[j..].chars().next().map_or(1, char::len_utf8);
            }
            if let Some(end) = found {
                sb.push(line, 0, end, TokKind::String);
                *state = LineState::Normal;
                i = end;
            } else {
                sb.push(line, 0, line.len(), TokKind::String);
                return;
            }
        }
        LineState::BacktickString => {
            let mut j = 0;
            let mut found = None;
            while j < b.len() {
                if lang == Lang::TsJs && b[j] == b'\\' && j + 1 < b.len() {
                    let next_len = line[j + 1..].chars().next().map_or(1, char::len_utf8);
                    j += 1 + next_len;
                    continue;
                }
                if b[j] == b'`' {
                    found = Some(j + 1);
                    break;
                }
                j += line[j..].chars().next().map_or(1, char::len_utf8);
            }
            if let Some(end) = found {
                sb.push(line, 0, end, TokKind::String);
                *state = LineState::Normal;
                i = end;
            } else {
                sb.push(line, 0, line.len(), TokKind::String);
                return;
            }
        }
        LineState::RustRawString(hashes) => {
            if let Some(end) = find_rust_raw_end(b, 0, hashes) {
                sb.push(line, 0, end, TokKind::String);
                *state = LineState::Normal;
                i = end;
            } else {
                sb.push(line, 0, line.len(), TokKind::String);
                return;
            }
        }
        LineState::Normal | LineState::HtmlComment | LineState::MdFence(_) => {}
    }

    // Rust attributes `#[...]` / `#![...]` or C/Swift `#directive` at start of line
    if i == 0 && matches!(lang, Lang::CLike | Lang::Swift) {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if trimmed.starts_with('#') {
            let mut end = indent + 1;
            while end < b.len() && b[end] == b' ' {
                end += 1;
            }
            while end < b.len() && is_ident_cont(b[end]) {
                end += 1;
            }
            sb.push(line, indent, end, TokKind::Attribute);
            i = end;
        }
    }

    while i < b.len() {
        let c = b[i];
        // Indentation and gaps start no token.
        if c == b' ' {
            i += 1;
            continue;
        }

        // Comments
        if lang.supports_c_comments() && c == b'/' && i + 1 < b.len() {
            if b[i + 1] == b'/' {
                sb.push(line, i, line.len(), TokKind::Comment);
                break;
            }
            if b[i + 1] == b'*' {
                let start = i;
                let nested = lang.supports_nested_block_comments();
                let mut depth: u8 = 1;
                i += 2;
                while i + 1 < b.len() && depth > 0 {
                    if nested && b[i] == b'/' && b[i + 1] == b'*' {
                        depth = depth.saturating_add(1);
                        i += 2;
                    } else if b[i] == b'*' && b[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                if depth > 0 {
                    *state = LineState::BlockComment(depth);
                    sb.push(line, start, line.len(), TokKind::Comment);
                    break;
                } else {
                    sb.push(line, start, i, TokKind::Comment);
                    continue;
                }
            }
        }
        if lang.supports_hash_comments() && c == b'#' {
            sb.push(line, i, line.len(), TokKind::Comment);
            break;
        }
        if lang == Lang::Sql && c == b'-' && b.get(i + 1) == Some(&b'-') {
            sb.push(line, i, line.len(), TokKind::Comment);
            break;
        }

        // Rust raw strings: r#"..."# / br#"..."#
        if lang == Lang::Rust
            && matches!(c, b'r' | b'b')
            && let Some((after_open, hashes)) = rust_raw_string_start(b, i)
        {
            let start = i;
            if let Some(end) = find_rust_raw_end(b, after_open, hashes) {
                sb.push(line, start, end, TokKind::String);
                i = end;
            } else {
                sb.push(line, start, line.len(), TokKind::String);
                *state = LineState::RustRawString(hashes);
                break;
            }
            continue;
        }

        // Triple-quoted strings (Python / Swift / Kotlin)
        if matches!(lang, Lang::Python | Lang::Swift | Lang::CLike)
            && matches!(c, b'"' | b'\'')
            && i + 2 < b.len()
            && b[i + 1] == c
            && b[i + 2] == c
        {
            let start = i;
            let pat = [c, c, c];
            let mut j = i + 3;
            let mut found = None;
            while j + 2 < b.len() {
                if b[j] == b'\\' && j + 1 < b.len() {
                    let next_len = line[j + 1..].chars().next().map_or(1, char::len_utf8);
                    j += 1 + next_len;
                    continue;
                }
                if b[j..j + 3] == pat {
                    found = Some(j + 3);
                    break;
                }
                j += line[j..].chars().next().map_or(1, char::len_utf8);
            }
            if let Some(end) = found {
                sb.push(line, start, end, TokKind::String);
                i = end;
            } else {
                sb.push(line, start, line.len(), TokKind::String);
                *state = LineState::TripleString(c);
                break;
            }
            continue;
        }

        // Backtick strings (TS/JS template literals, Go raw strings)
        if matches!(lang, Lang::TsJs | Lang::Go | Lang::Shell) && c == b'`' {
            let start = i;
            let mut j = i + 1;
            let mut found = None;
            while j < b.len() {
                if lang == Lang::TsJs && b[j] == b'\\' && j + 1 < b.len() {
                    let next_len = line[j + 1..].chars().next().map_or(1, char::len_utf8);
                    j += 1 + next_len;
                    continue;
                }
                if b[j] == b'`' {
                    found = Some(j + 1);
                    break;
                }
                j += line[j..].chars().next().map_or(1, char::len_utf8);
            }
            if let Some(end) = found {
                sb.push(line, start, end, TokKind::String);
                i = end;
            } else {
                sb.push(line, start, line.len(), TokKind::String);
                if matches!(lang, Lang::TsJs | Lang::Go) {
                    *state = LineState::BacktickString;
                }
                break;
            }
            continue;
        }

        // Double-quoted strings (with JSON key detection)
        if c == b'"' {
            let start = i;
            let end = scan_quoted(line, i, b'"', true);
            if lang == Lang::Json {
                let mut k = end;
                while k < b.len() && b[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k < b.len() && b[k] == b':' {
                    sb.push(line, start, end, TokKind::Property);
                } else {
                    sb.push(line, start, end, TokKind::String);
                }
            } else {
                sb.push(line, start, end, TokKind::String);
            }
            i = end;
            continue;
        }

        // Single-quoted strings / Rust lifetimes & char literals
        if c == b'\'' {
            if lang == Lang::Rust {
                // Char literal `'x'`, `'é'`, `'🚀'`, or `'\n'` vs lifetime `'a` / `'static`
                if i + 2 < b.len() && b[i + 1] == b'\\' {
                    let end = scan_quoted(line, i, b'\'', true);
                    sb.push(line, i, end, TokKind::String);
                    i = end;
                    continue;
                } else if let Some(ch) = line[i + 1..].chars().next()
                    && b.get(i + 1 + ch.len_utf8()) == Some(&b'\'')
                {
                    let end = i + 2 + ch.len_utf8();
                    sb.push(line, i, end, TokKind::String);
                    i = end;
                    continue;
                } else if i + 1 < b.len() && is_ident_start(b[i + 1]) {
                    let start = i;
                    i += 1;
                    while i < b.len() && is_ident_cont(b[i]) {
                        i += 1;
                    }
                    sb.push(line, start, i, TokKind::Attribute);
                    continue;
                }
            } else {
                let start = i;
                let end = scan_quoted(line, i, b'\'', lang != Lang::Shell && lang != Lang::Sql);
                sb.push(line, start, end, TokKind::String);
                i = end;
                continue;
            }
        }

        // Attributes / Decorators (`@objc`, `@dataclass`, `#[derive(...)]`)
        if c == b'@'
            && matches!(
                lang,
                Lang::Swift | Lang::Python | Lang::TsJs | Lang::CLike | Lang::Css
            )
            && i + 1 < b.len()
            && is_ident_start(b[i + 1])
        {
            let start = i;
            i += 1;
            while i < b.len() && (is_ident_cont(b[i]) || b[i] == b'-') {
                i += 1;
            }
            sb.push(line, start, i, TokKind::Attribute);
            continue;
        }
        if lang == Lang::Rust
            && c == b'#'
            && (b.get(i + 1) == Some(&b'[')
                || (b.get(i + 1) == Some(&b'!') && b.get(i + 2) == Some(&b'[')))
        {
            let start = i;
            if let Some(rel) = line[i..].find(']') {
                let end = i + rel + 1;
                sb.push(line, start, end, TokKind::Attribute);
                i = end;
                continue;
            }
        }

        // Shell `$VAR` / `${VAR}`
        if lang == Lang::Shell && c == b'$' && i + 1 < b.len() {
            let start = i;
            i += 1;
            if b[i] == b'{' {
                while i < b.len() && b[i] != b'}' {
                    i += 1;
                }
                if i < b.len() {
                    i += 1;
                }
            } else {
                while i < b.len() && is_ident_cont(b[i]) {
                    i += 1;
                }
            }
            if i > start + 1 {
                sb.push(line, start, i, TokKind::Property);
                continue;
            }
        }

        // CSS hex colors `#aabbcc`
        if lang == Lang::Css && c == b'#' && i + 1 < b.len() && b[i + 1].is_ascii_hexdigit() {
            let start = i;
            i += 1;
            while i < b.len() && b[i].is_ascii_hexdigit() {
                i += 1;
            }
            sb.push(line, start, i, TokKind::Number);
            continue;
        }

        // Numbers
        if c.is_ascii_digit() {
            let start = i;
            i = scan_number(b, i);
            sb.push(line, start, i, TokKind::Number);
            continue;
        }

        // Identifiers, keywords, types, macros, functions, CSS properties
        if is_ident_start(c) {
            let start = i;
            i += 1;
            while i < b.len() && (is_ident_cont(b[i]) || (lang == Lang::Css && b[i] == b'-')) {
                i += 1;
            }
            let word = &line[start..i];
            if lang == Lang::Rust && i < b.len() && b[i] == b'!' {
                i += 1;
                sb.push(line, start, i, TokKind::Attribute);
                continue;
            }
            if is_keyword(lang, word) {
                sb.push(line, start, i, TokKind::Keyword);
            } else if is_constant(lang, word) {
                sb.push(line, start, i, TokKind::Constant);
            } else if is_builtin_type(lang, word) {
                sb.push(line, start, i, TokKind::Type);
            } else if lang == Lang::Css {
                let mut k = i;
                while k < b.len() && b[k] == b' ' {
                    k += 1;
                }
                if k < b.len() && b[k] == b':' {
                    sb.push(line, start, i, TokKind::Property);
                }
            } else {
                let mut k = i;
                while k < b.len() && b[k] == b' ' {
                    k += 1;
                }
                if k < b.len() && b[k] == b'(' {
                    sb.push(line, start, i, TokKind::Function);
                } else if is_pascal_type(word) {
                    sb.push(line, start, i, TokKind::Type);
                } else if is_screaming_const(word) {
                    sb.push(line, start, i, TokKind::Constant);
                }
            }
            continue;
        }

        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
}

/// The language to highlight `file` as, if it gets highlighted at all.
fn file_lang(file: &DiffFile) -> Option<Lang> {
    if file.binary || file.hunks.is_empty() || file.is_generated() {
        return None;
    }
    Some(Lang::from_path(file.path())).filter(|&l| l != Lang::Plain)
}

/// What highlighting one hunk needs; hunks are independent of each other.
#[derive(Copy, Clone)]
struct HunkPass {
    lang: Lang,
    old: bool,
    new: bool,
}

impl HunkPass {
    fn of(file: &DiffFile) -> Option<Self> {
        Some(Self {
            lang: file_lang(file)?,
            old: file.deletions > 0,
            new: file.status != "deleted",
        })
    }

    fn run(self, h: &mut DiffHunk, pal: Palette, sb: &mut SpanBuilder) {
        // Spans from an earlier run would keep their buffer.
        for l in &mut h.lines {
            l.spans = Slice::default();
        }
        if self.old {
            let mut old_state = LineState::Normal;
            for l in &mut h.lines {
                if l.kind != DiffLineKind::Add && l.text.len() <= MAX_HIGHLIGHT_LINE_BYTES {
                    highlight_code_line(&l.text, self.lang, &mut old_state, pal, sb);
                    if l.kind == DiffLineKind::Del {
                        l.spans = sb.finish();
                    } else {
                        sb.discard();
                    }
                }
            }
        }
        if self.new {
            let mut new_state = LineState::Normal;
            for l in &mut h.lines {
                if l.kind != DiffLineKind::Del && l.text.len() <= MAX_HIGHLIGHT_LINE_BYTES {
                    highlight_code_line(&l.text, self.lang, &mut new_state, pal, sb);
                    l.spans = sb.finish();
                }
            }
        }
        sb.attach(h.lines.iter_mut().map(|l| &mut l.spans));
    }
}

/// Highlights a single `DiffFile` on the calling thread.
pub fn highlight_file(file: &mut DiffFile, pal: Palette) {
    let Some(pass) = HunkPass::of(file) else {
        return;
    };
    let mut sb = SpanBuilder::new(pal);
    for h in &mut file.hunks {
        pass.run(h, pal, &mut sb);
    }
}

/// Highlights all files in a diff. Zero static memory overhead; spreads hunks
/// across threads for larger diffs.
pub fn highlight_files(files: &mut [DiffFile], pal: Palette) {
    let total_lines: usize = files.iter().map(|f| f.line_count()).sum();
    if total_lines < PARALLEL_HIGHLIGHT_LINES {
        for f in files {
            highlight_file(f, pal);
        }
        return;
    }
    // Runs of hunks big enough that taking one from the shared queue costs nothing.
    let mut jobs: Vec<Vec<(HunkPass, &mut DiffHunk)>> = Vec::new();
    let (mut job, mut lines) = (Vec::new(), 0);
    for f in files {
        let Some(pass) = HunkPass::of(f) else {
            continue;
        };
        for h in &mut f.hunks {
            lines += h.lines.len();
            job.push((pass, h));
            if lines >= total_lines / 64 {
                jobs.push(std::mem::take(&mut job));
                lines = 0;
            }
        }
    }
    jobs.push(job);
    let threads = jobs.len();
    par::for_each(jobs.into_iter(), threads, |job| {
        let mut sb = SpanBuilder::new(pal);
        for (pass, h) in job {
            pass.run(h, pal, &mut sb);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diffparse::parse_unified_diff;

    fn test_palette() -> Palette {
        Palette::soft(true, [120, 120, 120, 255])
    }

    #[test]
    fn highlight_span_is_compact_and_skips_whitespace() {
        assert_eq!(std::mem::size_of::<HighlightSpan>(), 16);
        let patch = "\
diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,1 +1,4 @@
 fn hello() {
+    /* multi-line
+       comment */
+    let count: u32 = 42; // trailing
";
        let mut files = parse_unified_diff(patch);
        highlight_files(&mut files, test_palette());
        let added = &files[0].hunks[0].lines[3];
        assert!(!added.spans.is_empty());
        for sp in added.spans.iter() {
            let slice = &added.text[sp.start as usize..sp.end as usize];
            assert!(
                !slice.bytes().all(|b| b.is_ascii_whitespace()),
                "whitespace-only span should be omitted: {slice:?}"
            );
        }
        // Verify multi-line block comment carried to line 2
        let mid_comment = &files[0].hunks[0].lines[2];
        assert!(mid_comment.spans.iter().any(|s| s.italic()));
    }

    #[test]
    fn hunk_boundaries_reset_multiline_state() {
        let patch = "\
diff --git a/src/a.rs b/src/a.rs
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,2 +1,2 @@
+/* unclosed comment in hunk 1
+   still comment
@@ -50,1 +50,2 @@
 fn real_code() {
+    let x = 123;
";
        let mut files = parse_unified_diff(patch);
        highlight_files(&mut files, test_palette());
        let hunk2_added = &files[0].hunks[1].lines[1];
        assert!(
            hunk2_added.spans.iter().all(|s| !s.italic()),
            "unclosed comment from hunk 1 must not bleed into hunk 2"
        );
    }

    #[test]
    fn highlights_multiple_languages_utf8_safely() {
        let samples = [
            (
                "app.swift",
                "@MainActor final class App: ObservableObject { let s = \"héllo \\é 🚀\" }",
            ),
            (
                "index.tsx",
                "export async function render(x: string): Promise<void> { return `hi \\— ${x}`; }",
            ),
            (
                "main.py",
                "@dataclass\ndef run(name: str = \"\"\"α\\βγ\"\"\") -> None: # comment",
            ),
            (
                "lib.rs",
                "let c = 'é'; let e = '🚀'; let s = \"\\—\"; let r: &'static str = r#\"ok\"#;",
            ),
            (
                "config.json",
                "  \"version\": \"0.3.0\", \"enabled\": true, \"count\": 42",
            ),
            (
                "README.md",
                "## Heading with `code` and [link](https://example.com)",
            ),
        ];
        let pal = test_palette();
        for (path, line) in samples {
            let lang = Lang::from_path(path);
            let mut st = LineState::Normal;
            let mut sb = SpanBuilder::new(pal);
            highlight_code_line(line, lang, &mut st, pal, &mut sb);
            let spans = std::mem::take(&mut sb.out);
            assert!(!spans.is_empty(), "expected spans for {path}");
            for sp in spans.iter() {
                assert!(line.is_char_boundary(sp.start as usize));
                assert!(line.is_char_boundary(sp.end as usize));
                assert!(sp.start < sp.end);
            }
        }
    }
}
