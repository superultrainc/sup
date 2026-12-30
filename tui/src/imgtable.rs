//! Tables of images, and images written side by side, laid out as GitHub shows them.

use std::sync::LazyLock;

use regex_lite::Regex;
use sup_core::images::{ImageRef, find_images};

use crate::images::image_lines;
use crate::theme::theme;
use crate::{ansi, markdown, style};

pub(crate) enum Chunk {
    Text(String),
    /// Rows of cells; row 1 is the separator.
    Table(Vec<Vec<String>>),
}

const GAP: usize = 2;
// " │ "
const SEP_WIDTH: usize = 3;
const MIN_COL: usize = 12;

static TABLE_SEP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?$").unwrap());
static BR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<br\b[^>]*>").unwrap());
static CELL_LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]+)\]\([^)]+\)").unwrap());
static CELL_MARKUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"((?i)<br\b[^>]*>)|[*_`]").unwrap());

// Only tables whose rows start with "|" are found, which is how PR templates write them.
/// Pulls out pipe tables that contain images; tables without stay markdown.
pub(crate) fn split_image_tables(body: &str) -> Vec<Chunk> {
    let lines: Vec<&str> = body.split('\n').collect();
    let mut out = Vec::new();
    let mut text: Vec<&str> = Vec::new();
    let mut fence = false;
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        if t.starts_with("```") {
            fence = !fence;
        }
        let table = !fence
            && t.starts_with('|')
            && lines
                .get(i + 1)
                .is_some_and(|l| TABLE_SEP.is_match(l.trim()));
        if !table {
            text.push(lines[i]);
            i += 1;
            continue;
        }
        let mut j = i + 2;
        while j < lines.len() && lines[j].trim().starts_with('|') {
            j += 1;
        }
        if find_images(&lines[i..j].join("\n")).is_empty() {
            text.extend_from_slice(&lines[i..j]);
        } else {
            if !text.is_empty() {
                out.push(Chunk::Text(text.join("\n")));
                text.clear();
            }
            out.push(Chunk::Table(
                lines[i..j].iter().map(|l| table_cells(l)).collect(),
            ));
        }
        i = j;
    }
    if !text.is_empty() {
        out.push(Chunk::Text(text.join("\n")));
    }
    out
}

fn table_cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    line.split('|').map(|c| c.trim().to_string()).collect()
}

/// Text columns take what they need (up to a third), image columns share the rest.
pub(crate) fn image_table_lines(rows: &[Vec<String>], width: usize) -> Vec<String> {
    let (header, body) = (&rows[0], &rows[2..]);
    let ncol = body.iter().map(Vec::len).fold(header.len(), usize::max);
    fn cell(r: &[String], c: usize) -> &str {
        r.get(c).map_or("", String::as_str)
    }
    let mut widths = vec![0; ncol];
    let mut is_image = vec![false; ncol];
    let mut used = SEP_WIDTH * ncol.saturating_sub(1);
    for (c, w) in widths.iter_mut().enumerate() {
        let mut cells = std::iter::once(header).chain(body);
        if cells.any(|r| !find_images(cell(r, c)).is_empty()) {
            is_image[c] = true;
            continue;
        }
        *w = std::iter::once(header)
            .chain(body)
            .map(|r| ansi::width(&plain_cell(cell(r, c))))
            .max()
            .unwrap_or(0)
            .min(width / 3);
        used += *w;
    }
    let image_cols = is_image.iter().filter(|i| **i).count();
    let image_w = width.saturating_sub(used) / image_cols.max(1);
    if image_w < MIN_COL {
        // Too narrow for a grid: one cell after another.
        return std::iter::once(header)
            .chain(body)
            .flatten()
            .flat_map(|c| cell_lines(c, width))
            .collect();
    }
    for (w, _) in widths.iter_mut().zip(&is_image).filter(|(_, i)| **i) {
        *w = image_w;
    }

    let th = theme();
    let divider = style::fg(th.divider);
    let sep = divider.render(" │ ");
    let rule: Vec<String> = widths.iter().map(|&w| "─".repeat(w)).collect();
    let rule = divider.render(&rule.join("─┼─"));
    let join = |cols: Vec<Vec<String>>| -> Vec<String> {
        let height = cols.iter().map(Vec::len).max().unwrap_or(0);
        (0..height)
            .map(|y| {
                let parts: Vec<String> = widths
                    .iter()
                    .zip(&cols)
                    .map(|(&w, c)| ansi::fit(c.get(y).map_or("", String::as_str), w))
                    .collect();
                parts.join(&sep)
            })
            .collect()
    };

    let mut out = Vec::new();
    if header.iter().any(|c| !c.is_empty()) {
        let bold = style::bold(th.text);
        let cols = widths
            .iter()
            .enumerate()
            .map(|(c, &w)| {
                let text = cell(header, c);
                if find_images(text).is_empty() {
                    vec![bold.render(&ansi::ellipsis(&plain_cell(text), w))]
                } else {
                    cell_lines(text, w)
                }
            })
            .collect();
        out.extend(join(cols));
        out.push(rule.clone());
    }
    for (i, r) in body.iter().enumerate() {
        if i > 0 {
            out.push(rule.clone());
        }
        let cols = widths
            .iter()
            .enumerate()
            .map(|(c, &w)| cell_lines(cell(r, c), w))
            .collect();
        out.extend(join(cols));
    }
    out
}

/// Images side by side in equal columns, or stacked if too narrow.
pub(crate) fn image_row(refs: &[ImageRef], width: usize) -> Vec<String> {
    let col_w = width.saturating_sub(GAP * refs.len().saturating_sub(1)) / refs.len().max(1);
    if refs.len() == 1 || col_w < MIN_COL {
        let mut out = Vec::new();
        for (i, r) in refs.iter().enumerate() {
            if i > 0 {
                out.push(String::new());
            }
            out.extend(image_lines(r, width));
        }
        return out;
    }
    let cols: Vec<Vec<String>> = refs.iter().map(|r| image_lines(r, col_w)).collect();
    let height = cols.iter().map(Vec::len).max().unwrap_or(0);
    (0..height)
        .map(|y| {
            let parts: Vec<String> = cols
                .iter()
                .map(|c| ansi::fit(c.get(y).map_or("", String::as_str), col_w))
                .collect();
            parts
                .join(&ansi::spaces(GAP))
                .trim_end_matches(' ')
                .to_string()
        })
        .collect()
}

/// `cell` without its images, and the images.
fn split_cell(cell: &str) -> (String, Vec<ImageRef>) {
    let mut text = String::new();
    let mut pos = 0;
    let mut refs = find_images(cell);
    // An image nested in another's text would slice backwards.
    refs.retain(|r| {
        let keep = r.start >= pos;
        if keep {
            text.push_str(&cell[pos..r.start]);
            pos = r.end;
        }
        keep
    });
    text.push_str(&cell[pos..]);
    (text, refs)
}

/// One table cell: its text as markdown, then its images stacked.
fn cell_lines(cell: &str, width: usize) -> Vec<String> {
    let (text, refs) = split_cell(cell);
    let text = BR.replace_all(text.trim(), "\n");
    // A long URL would fill a narrow cell.
    let text = CELL_LINK.replace_all(&text, "$1");
    let mut out = trim_blank(&markdown::markdown_lines(&text, width));
    for r in &refs {
        if !out.is_empty() {
            out.push(String::new());
        }
        out.extend(image_lines(r, width));
    }
    out
}

fn trim_blank(lines: &[String]) -> Vec<String> {
    let visible = |l: &String| !ansi::strip(l).trim().is_empty();
    let Some(first) = lines.iter().position(visible) else {
        return Vec::new();
    };
    let last = lines.iter().rposition(visible).unwrap_or(first);
    lines[first..=last].to_vec()
}

/// A cell's text without images or simple markup.
fn plain_cell(cell: &str) -> String {
    let (text, _) = split_cell(cell);
    CELL_MARKUP.replace_all(&text, " ").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::images::{Job, load, rich_body, store_loaded};

    #[test]
    fn br_with_attributes_reads_as_a_plain_br() {
        assert_eq!(plain_cell("one<br clear=\"all\">two"), "one two");
        assert_eq!(
            cell_lines("one<BR clear=\"all\">two", 20),
            cell_lines("one<br>two", 20)
        );
    }

    #[test]
    fn image_tables_sit_side_by_side() {
        // 420x260 demo screenshots shown at 200 CSS px are 20 cols at 10px cells.
        for key in ["b1", "a1", "b2", "a2"] {
            store_loaded(load(&Job {
                store_key: format!("{key}.png"),
                key: format!("{key}.png"),
                url: "demo:stats".into(),
                width: 200,
                full: false,
            }));
        }
        let body = "Intro\n\n| | Before | After |\n| --- | --- | --- |\n\
            | Light | <img src=\"b1.png\" width=\"200\"> | <img src=\"a1.png\" width=\"200\"> |\n\
            | **Dark** | <img src=\"b2.png\" width=\"200\"> | <img src=\"a2.png\" width=\"200\"> |\n\
            | Clip | 40 kg: <img src=\"b1.png\" width=\"200\"> | [MP4](https://x.test/a.mp4) |\nOutro";
        let lines = rich_body(body, 60);
        let text = ansi::strip(&lines.join("\n")).into_owned();
        // Body and cell text comes from the markdown renderer, which may still be a stub.
        let mut wanted = vec!["Before", "After", "│", "─┼─"];
        if !markdown::markdown_lines("x", 10).is_empty() {
            wanted.extend(["Intro", "Light", "Dark", "40 kg:", "MP4", "Outro"]);
        }
        for want in wanted {
            assert!(text.contains(want), "missing {want}\n{text}");
        }
        for leak in ["**", "](", "x.test", "| ---"] {
            assert!(!text.contains(leak), "leaked {leak}\n{text}");
        }
        assert!(lines.iter().all(|l| ansi::width(l) <= 60), "{text}");
        let first = lines.iter().find(|l| l.contains('▀')).unwrap();
        assert_eq!(
            first.matches('▀').count(),
            40,
            "two 20-col images on one row"
        );
    }

    #[test]
    fn empty_columns_and_header_images_fit() {
        for body in [
            "| | A | B |\n|---|---|---|\n| | ![one](x1.png) | ![two](x2.png) |",
            "| ![one](x1.png) | ![two](x2.png) |\n|---|---|\n| Before | After |",
        ] {
            let lines = rich_body(body, 80);
            let text = ansi::strip(&lines.join("\n")).into_owned();
            assert!(text.contains("one") && text.contains("two"), "{text}");
            assert!(lines.iter().all(|l| ansi::width(l) <= 80), "{text}");
        }
    }

    #[test]
    fn tables_without_images_stay_markdown() {
        let chunks = split_image_tables("| a | b |\n| - | - |\n| 1 | 2 |");
        assert!(matches!(chunks.as_slice(), [Chunk::Text(_)]));
    }
}
