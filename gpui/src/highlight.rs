//! Syntax highlighting for parsed diff files using `syntect`, run in parallel off the UI thread.
//! Automatically adapts between dark and light syntax themes based on the active theme.

use std::path::Path;
use std::sync::{Mutex, OnceLock};

use gpui::Rgba;
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Style, Theme as SyntectTheme, ThemeSet};
use syntect::parsing::SyntaxSet;

use crate::diffparse::{DiffFile, DiffLineKind, HighlightSpan};
use crate::theme::{Theme, current_theme};

const MAX_HIGHLIGHT_LINES: usize = 2500;
const MAX_HIGHLIGHT_LINE_BYTES: usize = 1000;

fn syntax_set() -> &'static SyntaxSet {
    static SS: OnceLock<SyntaxSet> = OnceLock::new();
    SS.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn highlight_theme(is_dark: bool) -> &'static SyntectTheme {
    static DARK_TH: OnceLock<SyntectTheme> = OnceLock::new();
    static LIGHT_TH: OnceLock<SyntectTheme> = OnceLock::new();
    if is_dark {
        DARK_TH.get_or_init(|| {
            let ts = ThemeSet::load_defaults();
            ts.themes
                .get("base16-eighties.dark")
                .or_else(|| ts.themes.get("base16-ocean.dark"))
                .or_else(|| ts.themes.values().next())
                .cloned()
                .unwrap_or_default()
        })
    } else {
        LIGHT_TH.get_or_init(|| {
            let ts = ThemeSet::load_defaults();
            ts.themes
                .get("InspiredGitHub")
                .or_else(|| ts.themes.get("base16-ocean.light"))
                .or_else(|| ts.themes.values().next())
                .cloned()
                .unwrap_or_default()
        })
    }
}

fn syntax_for_path(path: &str) -> Option<&'static syntect::parsing::SyntaxReference> {
    let ss = syntax_set();
    let p = Path::new(path);
    if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
        let mapped = match ext {
            "tsx" | "jsx" | "ts" => "js",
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

fn rgba_to_u8(c: Rgba) -> [u8; 4] {
    [
        (c.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.b.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.a.clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

fn syntect_to_u8(style: Style, ui_theme: Theme) -> [u8; 4] {
    let c = style.foreground;
    if ui_theme.is_dark {
        if c.r > 210 && c.g > 210 && c.b > 210 {
            return rgba_to_u8(ui_theme.text);
        }
        // base16-eighties maps struct fields/variables to salmon-red (~#f2777a),
        // which collides with diff deletion coral; map it softly to warm theme text.
        if c.r > 220 && c.g < 140 && c.b < 140 {
            return rgba_to_u8(ui_theme.text_secondary);
        }
        // Lift dim low-saturation comment grays (#747369 in base16-eighties) to
        // full-opacity secondary foreground so comments maintain >= 4.5:1 contrast
        // on both addition and deletion diff backgrounds.
        let max_c = c.r.max(c.g).max(c.b);
        let min_c = c.r.min(c.g).min(c.b);
        if max_c < 155 && max_c.saturating_sub(min_c) < 35 {
            return rgba_to_u8(ui_theme.text_secondary);
        }
    } else if c.r < 55 && c.g < 55 && c.b < 55 {
        return rgba_to_u8(ui_theme.text);
    }
    [c.r, c.g, c.b, 255]
}

/// Highlights one `DiffFile` by running the syntax highlighter across old and new sides separately.
#[allow(dead_code)]
pub fn highlight_file(file: &mut DiffFile) {
    let ui_theme = current_theme();
    highlight_file_with_theme(file, ui_theme);
}

fn highlight_file_with_theme(file: &mut DiffFile, ui_theme: Theme) {
    if file.binary || file.is_generated() || file.line_count() > MAX_HIGHLIGHT_LINES {
        return;
    }
    let Some(syntax) = syntax_for_path(file.path()) else {
        return;
    };
    let ss = syntax_set();
    let theme = highlight_theme(ui_theme.is_dark);

    let mut line_buf = String::with_capacity(128);

    if file.deletions > 0 {
        let mut old_hl = HighlightLines::new(syntax, theme);
        for h in &mut file.hunks {
            for l in &mut h.lines {
                if l.kind != DiffLineKind::Add && l.text.len() <= MAX_HIGHLIGHT_LINE_BYTES {
                    line_buf.clear();
                    line_buf.push_str(&l.text);
                    line_buf.push('\n');
                    if let Ok(ranges) = old_hl.highlight_line(&line_buf, ss)
                        && l.kind == DiffLineKind::Del
                    {
                        l.spans = to_spans(&l.text, &ranges, ui_theme);
                    }
                }
            }
        }
    }

    if file.status != "deleted" {
        let mut new_hl = HighlightLines::new(syntax, theme);
        for h in &mut file.hunks {
            for l in &mut h.lines {
                if l.kind != DiffLineKind::Del && l.text.len() <= MAX_HIGHLIGHT_LINE_BYTES {
                    line_buf.clear();
                    line_buf.push_str(&l.text);
                    line_buf.push('\n');
                    if let Ok(ranges) = new_hl.highlight_line(&line_buf, ss) {
                        l.spans = to_spans(&l.text, &ranges, ui_theme);
                    }
                }
            }
        }
    }
}

fn to_spans(line_text: &str, ranges: &[(Style, &str)], ui_theme: Theme) -> Box<[HighlightSpan]> {
    let default_rgba = rgba_to_u8(ui_theme.text);
    let mut out: Vec<HighlightSpan> = Vec::new();
    let mut off = 0usize;
    let max_len = line_text.len();
    for (style, slice) in ranges {
        let trimmed = slice.strip_suffix('\n').unwrap_or(slice);
        if trimmed.is_empty() {
            continue;
        }
        let end = (off + trimmed.len()).min(max_len);
        if end > off {
            let rgba = syntect_to_u8(*style, ui_theme);
            let mut flags = 0u8;
            if style.font_style.contains(FontStyle::BOLD) {
                flags |= HighlightSpan::BOLD;
            }
            if style.font_style.contains(FontStyle::ITALIC) {
                flags |= HighlightSpan::ITALIC;
            }
            // Drop whitespace-only and default-text-color spans (typically 40-60% of a line).
            let is_default = flags == 0 && rgba == default_rgba;
            let is_ws = trimmed.bytes().all(|b| b.is_ascii_whitespace());
            if !is_default && !is_ws {
                let start_u32 = off as u32;
                let end_u32 = end as u32;
                if let Some(prev) = out.last_mut()
                    && prev.end == start_u32
                    && prev.rgba == rgba
                    && prev.flags == flags
                {
                    prev.end = end_u32;
                } else {
                    out.push(HighlightSpan {
                        start: start_u32,
                        end: end_u32,
                        rgba,
                        flags,
                    });
                }
            }
        }
        off = end;
        if off >= max_len {
            break;
        }
    }
    out.into_boxed_slice()
}

/// Highlights all files in parallel using a bounded work-stealing thread pool (max 8 workers)
/// so large 100+ file PRs never thrash OS thread creation.
pub fn highlight_files(files: &mut [DiffFile]) {
    let ui_theme = current_theme();
    if files.len() <= 1 {
        for f in files {
            highlight_file_with_theme(f, ui_theme);
        }
        return;
    }
    let _ = syntax_set();
    let _ = highlight_theme(ui_theme.is_dark);

    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(8)
        .min(files.len());
    let work = Mutex::new(files.iter_mut());

    std::thread::scope(|s| {
        for _ in 0..workers {
            let work_ref = &work;
            s.spawn(move || {
                loop {
                    let next = work_ref.lock().unwrap().next();
                    let Some(f) = next else {
                        break;
                    };
                    if !f.binary {
                        highlight_file_with_theme(f, ui_theme);
                    }
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diffparse::parse_unified_diff;

    #[test]
    fn highlight_span_is_compact_and_skips_whitespace() {
        assert_eq!(std::mem::size_of::<HighlightSpan>(), 16);
        let patch = "\
diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,1 +1,2 @@
 fn hello() {
+    let count = 42;
";
        let mut files = parse_unified_diff(patch);
        highlight_files(&mut files);
        let added = &files[0].hunks[0].lines[1];
        assert!(!added.spans.is_empty());
        for sp in added.spans.iter() {
            let slice = &added.text[sp.start as usize..sp.end as usize];
            assert!(
                !slice.bytes().all(|b| b.is_ascii_whitespace()),
                "whitespace-only span should be omitted: {slice:?}"
            );
        }
    }
}
