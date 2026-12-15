//! Syntax highlighting for parsed diff files using `syntect`, run in parallel off the UI thread.

use std::path::Path;
use std::sync::OnceLock;

use gpui::Rgba;
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Style, Theme, ThemeSet};
use syntect::parsing::SyntaxSet;

use crate::diffparse::{DiffFile, DiffLineKind, HighlightSpan};
use crate::theme::DARK;

const MAX_HIGHLIGHT_LINES: usize = 2500;
const MAX_HIGHLIGHT_LINE_BYTES: usize = 1000;

fn syntax_set() -> &'static SyntaxSet {
    static SS: OnceLock<SyntaxSet> = OnceLock::new();
    SS.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn highlight_theme() -> &'static Theme {
    static TH: OnceLock<Theme> = OnceLock::new();
    TH.get_or_init(|| {
        let ts = ThemeSet::load_defaults();
        ts.themes
            .get("base16-eighties.dark")
            .or_else(|| ts.themes.get("base16-ocean.dark"))
            .or_else(|| ts.themes.values().next())
            .cloned()
            .unwrap_or_default()
    })
}

fn syntax_for_path(path: &str) -> Option<&'static syntect::parsing::SyntaxReference> {
    let ss = syntax_set();
    let p = Path::new(path);
    if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
        // Common extension aliases not always in default sublime set
        let mapped = match ext {
            "tsx" | "jsx" => "js",
            "ts" => "js",
            "swift" => "rs",
            "kt" => "java",
            "toml" => "yaml",
            other => other,
        };
        if let Some(s) = ss.find_syntax_by_extension(ext) {
            return Some(s);
        }
        if let Some(s) = ss.find_syntax_by_extension(mapped) {
            return Some(s);
        }
    }
    if let Some(name) = p.file_name().and_then(|n| n.to_str())
        && let Some(s) = ss.find_syntax_by_name(name)
    {
        return Some(s);
    }
    None
}

fn syntect_to_rgba(style: Style) -> Rgba {
    let c = style.foreground;
    // Slightly warm near-white defaults toward Cinder Peak alabaster
    if c.r > 210 && c.g > 210 && c.b > 210 {
        return DARK.text;
    }
    Rgba {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: 1.0,
    }
}

/// Highlights one `DiffFile` by running the syntax highlighter across old and new sides separately.
pub fn highlight_file(file: &mut DiffFile) {
    if file.binary || file.line_count() > MAX_HIGHLIGHT_LINES {
        return;
    }
    let Some(syntax) = syntax_for_path(file.path()) else {
        return;
    };
    let ss = syntax_set();
    let theme = highlight_theme();

    // Old side (deletions + context, assigning to deletions)
    let mut old_hl = HighlightLines::new(syntax, theme);
    for h in &mut file.hunks {
        for l in &mut h.lines {
            if l.kind != DiffLineKind::Add && l.text.len() <= MAX_HIGHLIGHT_LINE_BYTES {
                let with_nl = format!("{}\n", l.text);
                if let Ok(ranges) = old_hl.highlight_line(&with_nl, ss)
                    && l.kind == DiffLineKind::Del
                {
                    l.spans = to_spans(&l.text, &ranges);
                }
            }
        }
    }

    // New side (additions + context, assigning to both)
    let mut new_hl = HighlightLines::new(syntax, theme);
    for h in &mut file.hunks {
        for l in &mut h.lines {
            if l.kind != DiffLineKind::Del && l.text.len() <= MAX_HIGHLIGHT_LINE_BYTES {
                let with_nl = format!("{}\n", l.text);
                if let Ok(ranges) = new_hl.highlight_line(&with_nl, ss) {
                    l.spans = to_spans(&l.text, &ranges);
                }
            }
        }
    }
}

fn to_spans(line_text: &str, ranges: &[(Style, &str)]) -> Vec<HighlightSpan> {
    let mut out = Vec::with_capacity(ranges.len());
    let mut off = 0usize;
    let max_len = line_text.len();
    for (style, slice) in ranges {
        let trimmed = slice.strip_suffix('\n').unwrap_or(slice);
        if trimmed.is_empty() {
            continue;
        }
        let end = (off + trimmed.len()).min(max_len);
        if end > off {
            out.push(HighlightSpan {
                start: off,
                end,
                fg: syntect_to_rgba(*style),
                bold: style.font_style.contains(FontStyle::BOLD),
                italic: style.font_style.contains(FontStyle::ITALIC),
            });
        }
        off = end;
        if off >= max_len {
            break;
        }
    }
    out
}

/// Highlights all files in parallel, biggest files first so one large file doesn't tail the batch.
pub fn highlight_files(files: &mut [DiffFile]) {
    if files.len() <= 1 {
        for f in files {
            highlight_file(f);
        }
        return;
    }
    // Warm OnceLocks before spawning threads
    let _ = syntax_set();
    let _ = highlight_theme();

    std::thread::scope(|s| {
        for f in files.iter_mut() {
            if !f.binary {
                s.spawn(move || highlight_file(f));
            }
        }
    });
}
