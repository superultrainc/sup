//! Lightweight GitHub-flavored markdown block & inline parser for PR descriptions and comments.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use regex_lite::Regex;

use crate::images::{
    clean_body, find_images, is_bot_action_href, is_bot_action_image, resolve_picture_tags,
};

#[derive(Clone, Debug)]
pub struct ParsedMarkdown {
    pub blocks: Vec<MdBlock>,
    pub has_images: bool,
    raw_len: usize,
    raw_head: u64,
    is_dark: bool,
}

fn fast_str_hash(s: &str, salt: u64) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    salt.hash(&mut h);
    s.hash(&mut h);
    h.finish()
}

fn head_sig(s: &str) -> u64 {
    let b = s.as_bytes();
    let mut acc = (b.len() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    for &byte in b.iter().take(16) {
        acc = acc.rotate_left(5) ^ (byte as u64);
    }
    for &byte in b.iter().rev().take(16) {
        acc = acc.rotate_left(7) ^ (byte as u64);
    }
    acc
}

/// Cached markdown block parser — eliminates per-frame regex & markdown reparsing during 120Hz slides/scrolls.
/// Uses bounded FIFO eviction (256 entries) so large multi-comment PRs never thrash the entire cache.
pub fn parse_markdown_cached(raw: &str) -> Arc<ParsedMarkdown> {
    struct BlockCache {
        map: HashMap<u64, Arc<ParsedMarkdown>>,
        order: VecDeque<u64>,
    }
    static CACHE: OnceLock<Mutex<BlockCache>> = OnceLock::new();
    let is_dark = crate::theme::current_theme().is_dark;
    let key = fast_str_hash(raw, is_dark as u64);
    let hsig = head_sig(raw);
    let cache = CACHE.get_or_init(|| {
        Mutex::new(BlockCache {
            map: HashMap::with_capacity(128),
            order: VecDeque::with_capacity(256),
        })
    });
    if let Ok(guard) = cache.lock()
        && let Some(hit) = guard.map.get(&key)
        && hit.raw_len == raw.len()
        && hit.raw_head == hsig
        && hit.is_dark == is_dark
    {
        return hit.clone();
    }
    let blocks = parse_markdown_with_theme(raw, is_dark);
    let has_images = blocks.iter().any(|b| match b {
        MdBlock::Image { .. } => true,
        MdBlock::Table(t) => t
            .headers
            .iter()
            .chain(t.rows.iter().flat_map(|r| r.iter()))
            .any(|c| !find_images(c).is_empty()),
        _ => false,
    });
    let entry = Arc::new(ParsedMarkdown {
        blocks,
        has_images,
        raw_len: raw.len(),
        raw_head: hsig,
        is_dark,
    });
    if let Ok(mut guard) = cache.lock() {
        if !guard.map.contains_key(&key) {
            if guard.map.len() >= 256
                && let Some(oldest) = guard.order.pop_front()
            {
                guard.map.remove(&oldest);
            }
            guard.order.push_back(key);
        }
        guard.map.insert(key, entry.clone());
    }
    entry
}

/// Cached inline markdown parser — avoids re-tokenizing bold/italic/code/link/image spans every render frame.
/// Uses bounded FIFO eviction (2048 entries) so busy PRs and wide tables never thrash on scroll.
pub fn parse_inline_cached(raw: &str) -> Arc<Vec<InlineSpan>> {
    struct InlineEntry {
        spans: Arc<Vec<InlineSpan>>,
        raw_len: usize,
        raw_head: u64,
    }
    struct InlineCache {
        map: HashMap<u64, InlineEntry>,
        order: VecDeque<u64>,
    }
    static CACHE: OnceLock<Mutex<InlineCache>> = OnceLock::new();
    let key = fast_str_hash(raw, 0);
    let hsig = head_sig(raw);
    let cache = CACHE.get_or_init(|| {
        Mutex::new(InlineCache {
            map: HashMap::with_capacity(512),
            order: VecDeque::with_capacity(2048),
        })
    });
    if let Ok(guard) = cache.lock()
        && let Some(hit) = guard.map.get(&key)
        && hit.raw_len == raw.len()
        && hit.raw_head == hsig
    {
        return hit.spans.clone();
    }
    let spans = Arc::new(parse_inline(raw));
    if let Ok(mut guard) = cache.lock() {
        if !guard.map.contains_key(&key) {
            if guard.map.len() >= 2048
                && let Some(oldest) = guard.order.pop_front()
            {
                guard.map.remove(&oldest);
            }
            guard.order.push_back(key);
        }
        guard.map.insert(
            key,
            InlineEntry {
                spans: spans.clone(),
                raw_len: raw.len(),
                raw_head: hsig,
            },
        );
    }
    spans
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MdTable {
    pub headers: Vec<String>,
    pub alignments: Vec<TableAlign>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MdBlock {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph(String),
    Bullet {
        text: String,
        checked: Option<bool>,
    },
    Numbered {
        marker: String,
        text: String,
    },
    Quote(String),
    CodeBlock {
        lang: String,
        code: String,
    },
    Table(MdTable),
    Image {
        url: String,
        alt: String,
        width: Option<u32>,
    },
    Rule,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineSpan {
    Text(String),
    Code(String),
    Bold(String),
    BoldCode(String),
    Italic(String),
    Link {
        label: String,
        url: String,
    },
    Image {
        url: String,
        alt: String,
        width: Option<u32>,
    },
}

fn html_anchor_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?is)<a\b[^>]*\bhref\s*=\s*["']([^"']*)["'][^>]*>(.*?)</a>"#).unwrap()
    })
}

fn md_linked_image_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"\[\s*!\[([^\]]*)\]\(\s*<?([^)\s>]+)>?(?:\s+"[^"]*")?\s*\)\s*\]\(\s*<?([^)\s>]+)>?(?:\s+"[^"]*")?\s*\)"#,
        )
        .unwrap()
    })
}

fn html_heading_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<h([1-6])\b[^>]*>(.*?)</h[1-6]>").unwrap())
}

fn html_summary_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<summary\b[^>]*>(.*?)</summary>").unwrap())
}

fn html_details_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)</?details\b[^>]*>").unwrap())
}

fn html_br_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)<br\b[^>]*>").unwrap())
}

fn html_bold_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<(?:b|strong)\b[^>]*>(.*?)</(?:b|strong)>").unwrap())
}

fn html_italic_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<(?:i|em)\b[^>]*>(.*?)</(?:i|em)>").unwrap())
}

fn html_code_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<code\b[^>]*>(.*?)</code>").unwrap())
}

fn html_table_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<table\b[^>]*>(.*?)</table>").unwrap())
}

fn html_tr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<tr\b[^>]*>(.*?)</tr>").unwrap())
}

fn html_cell_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<(th|td)\b([^>]*)>(.*?)</(?:th|td)>").unwrap())
}

fn html_align_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)\balign\s*=\s*["']?(left|center|right)["']?"#).unwrap())
}

fn html_wrapper_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?is)</?(?:sub|sup|p|div|span|small|center|section|article|header|footer|a|thead|tbody|tfoot)\b[^>]*>")
            .unwrap()
    })
}

/// Converts HTML `<table>...</table>` blocks into GFM pipe-table lines so they flow through
/// the unified table parser and renderer (including Before/After image tables).
fn convert_html_tables(s: &str) -> String {
    if !s.contains("<table") && !s.contains("<TABLE") {
        return s.to_string();
    }
    html_table_re()
        .replace_all(s, |tbl_cap: &regex_lite::Captures| {
            let inner = tbl_cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let mut rows: Vec<(bool, Vec<(String, TableAlign)>)> = Vec::new();
            for tr_cap in html_tr_re().captures_iter(inner) {
                let tr_inner = tr_cap.get(1).map(|m| m.as_str()).unwrap_or("");
                let mut cells = Vec::new();
                let mut has_th = false;
                for cell_cap in html_cell_re().captures_iter(tr_inner) {
                    let tag = cell_cap.get(1).map(|m| m.as_str()).unwrap_or("td");
                    if tag.eq_ignore_ascii_case("th") {
                        has_th = true;
                    }
                    let attrs = cell_cap.get(2).map(|m| m.as_str()).unwrap_or("");
                    let align = html_align_re()
                        .captures(attrs)
                        .and_then(|c| c.get(1))
                        .map(|m| match m.as_str().to_ascii_lowercase().as_str() {
                            "center" => TableAlign::Center,
                            "right" => TableAlign::Right,
                            _ => TableAlign::Left,
                        })
                        .unwrap_or(TableAlign::Left);
                    let raw_cell = cell_cap.get(3).map(|m| m.as_str()).unwrap_or("");
                    let with_br = html_br_re().replace_all(raw_cell, "\u{2028}");
                    let flat = with_br.replace(['\r', '\n'], " ").replace('|', "\\|");
                    cells.push((flat.trim().to_string(), align));
                }
                if !cells.is_empty() {
                    rows.push((has_th, cells));
                }
            }
            if rows.is_empty() {
                return String::new();
            }
            let ncol = rows.iter().map(|(_, c)| c.len()).max().unwrap_or(0);
            if ncol == 0 {
                return String::new();
            }
            let first_is_header = rows[0].0;
            let (header_cells, body_rows): (
                Vec<(String, TableAlign)>,
                &[(bool, Vec<(String, TableAlign)>)],
            ) = if first_is_header {
                (rows[0].1.clone(), &rows[1..])
            } else {
                (vec![(String::new(), TableAlign::Left); ncol], &rows[..])
            };
            let mut out = String::from("\n\n|");
            for c in 0..ncol {
                let text = header_cells.get(c).map(|(t, _)| t.as_str()).unwrap_or("");
                out.push(' ');
                out.push_str(text);
                out.push_str(" |");
            }
            out.push_str("\n|");
            for c in 0..ncol {
                let align = header_cells
                    .get(c)
                    .map(|(_, a)| *a)
                    .or_else(|| {
                        body_rows
                            .first()
                            .and_then(|(_, r)| r.get(c))
                            .map(|(_, a)| *a)
                    })
                    .unwrap_or(TableAlign::Left);
                let sep = match align {
                    TableAlign::Left => " --- |",
                    TableAlign::Center => " :---: |",
                    TableAlign::Right => " ---: |",
                };
                out.push_str(sep);
            }
            for (_, r) in body_rows {
                out.push_str("\n|");
                for c in 0..ncol {
                    let text = r.get(c).map(|(t, _)| t.as_str()).unwrap_or("");
                    out.push(' ');
                    out.push_str(text);
                    out.push_str(" |");
                }
            }
            out.push_str("\n\n");
            out
        })
        .into_owned()
}

fn decode_html_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    // Decode `&amp;` LAST so double-encoded entities like `&amp;lt;` become `&lt;` instead of `<`.
    s.replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Normalizes common GitHub/bot HTML (`<picture>`, `<h2>`, `<details>`, `<summary>`,
/// `<a href>`, `<sub>`, `&nbsp;`) outside fenced code blocks into clean markdown + `<img>`,
/// and strips web-only bot action buttons (e.g. Greptile Retrigger / Fix in Claude / Fix in Cursor).
fn normalize_github_html_segment(seg: &str, is_dark: bool) -> String {
    if !seg.contains('<') && !seg.contains('&') && !seg.contains("![") {
        return seg.to_string();
    }
    let s = resolve_picture_tags(seg, is_dark);
    let s = if s.contains("![") {
        md_linked_image_re()
            .replace_all(&s, |c: &regex_lite::Captures| {
                let alt = c.get(1).map(|m| m.as_str()).unwrap_or("");
                let img_url = c.get(2).map(|m| m.as_str()).unwrap_or("");
                let href = c.get(3).map(|m| m.as_str()).unwrap_or("");
                if is_bot_action_image(alt, img_url) || is_bot_action_href(href) {
                    String::new()
                } else {
                    format!("![{alt}]({img_url})")
                }
            })
            .into_owned()
    } else {
        s
    };
    if !s.contains('<') && !s.contains('&') {
        return s;
    }
    let s = html_anchor_re().replace_all(&s, |c: &regex_lite::Captures| {
        let href = c.get(1).map(|m| m.as_str()).unwrap_or("").trim();
        let inner = c.get(2).map(|m| m.as_str()).unwrap_or("").trim();
        if inner.is_empty() {
            return String::new();
        }
        // Linked image/badge: drop web-only bot control buttons, keep real screenshots/badges
        if inner.contains("<img") || inner.contains("<IMG") || inner.contains("![") {
            let imgs = find_images(inner);
            if !imgs.is_empty()
                && (is_bot_action_href(href)
                    || imgs.iter().all(|r| is_bot_action_image(&r.alt, &r.url)))
            {
                return String::new();
            }
            return format!(" {inner} ");
        }
        if href.is_empty() {
            inner.to_string()
        } else {
            format!("[{inner}]({href})")
        }
    });
    let s = html_details_re().replace_all(&s, "\n\n");
    let s = html_summary_re().replace_all(&s, |c: &regex_lite::Captures| {
        let inner = c.get(1).map(|m| m.as_str()).unwrap_or("").trim();
        if inner.is_empty() {
            String::new()
        } else if inner.contains("<h") || inner.contains("<H") {
            format!("\n\n{inner}\n\n")
        } else {
            format!("\n\n### {inner}\n\n")
        }
    });
    let s = html_heading_re().replace_all(&s, |c: &regex_lite::Captures| {
        let lvl = c
            .get(1)
            .and_then(|m| m.as_str().parse::<usize>().ok())
            .unwrap_or(2)
            .clamp(1, 6);
        let inner = c.get(2).map(|m| m.as_str()).unwrap_or("").trim();
        if inner.is_empty() {
            return String::new();
        }
        let hashes = "#".repeat(lvl);
        format!("\n\n{hashes} {inner}\n\n")
    });
    let s = convert_html_tables(&s);
    let s = html_bold_re().replace_all(&s, "**$1**");
    let s = html_italic_re().replace_all(&s, "*$1*");
    let s = html_code_re().replace_all(&s, "`$1`");
    // Preserve `<br>` inside GFM pipe-table lines as `\u{2028}` so cells stay on a single row
    let s = if s.contains("<br") || s.contains("<BR") {
        s.split_inclusive('\n')
            .map(|line| {
                if line.contains('|') && (line.contains("<br") || line.contains("<BR")) {
                    html_br_re().replace_all(line, "\u{2028}").into_owned()
                } else {
                    html_br_re().replace_all(line, "\n").into_owned()
                }
            })
            .collect::<String>()
    } else {
        s.into_owned()
    };
    let s = html_wrapper_re().replace_all(&s, "");
    decode_html_entities(&s)
}

fn normalize_github_html(raw: &str, is_dark: bool) -> String {
    if !raw.contains('<') && !raw.contains('&') && !raw.contains("![") {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut in_fence = false;
    let mut buf = String::new();
    for line in raw.split_inclusive('\n') {
        let is_fence = line.trim_start().starts_with("```");
        if is_fence {
            if !in_fence {
                out.push_str(&normalize_github_html_segment(&buf, is_dark));
                buf.clear();
                in_fence = true;
                out.push_str(line);
            } else {
                in_fence = false;
                out.push_str(line);
            }
        } else if in_fence {
            out.push_str(line);
        } else {
            buf.push_str(line);
        }
    }
    if !buf.is_empty() {
        out.push_str(&normalize_github_html_segment(&buf, is_dark));
    }
    out
}

#[allow(dead_code)]
pub fn parse_markdown(raw: &str) -> Vec<MdBlock> {
    parse_markdown_with_theme(raw, true)
}

pub fn parse_markdown_with_theme(raw: &str, is_dark: bool) -> Vec<MdBlock> {
    let cleaned = clean_body(raw);
    if cleaned.is_empty() {
        return Vec::new();
    }
    let normalized = normalize_github_html(&cleaned, is_dark);

    let mut blocks = Vec::new();
    let lines: Vec<&str> = normalized.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block
        if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest.trim().to_string();
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            blocks.push(MdBlock::CodeBlock {
                lang,
                code: code_lines.join("\n"),
            });
            continue;
        }

        // Horizontal rule
        if is_rule(trimmed) {
            blocks.push(MdBlock::Rule);
            i += 1;
            continue;
        }

        // Heading
        if let Some((level, text)) = parse_heading(trimmed) {
            blocks.push(MdBlock::Heading {
                level,
                text: text.to_string(),
            });
            i += 1;
            continue;
        }

        // Blockquote
        if trimmed.starts_with('>') {
            let mut q_lines = Vec::new();
            while i < lines.len() && lines[i].trim().starts_with('>') {
                let l = lines[i].trim().trim_start_matches('>').trim_start();
                q_lines.push(l);
                i += 1;
            }
            blocks.push(MdBlock::Quote(q_lines.join("\n")));
            continue;
        }

        // Bullet / task list item (inline badges/images stay inline!)
        if let Some((checked, text)) = parse_bullet(trimmed) {
            if is_image_only_line(text) {
                push_image_blocks(&mut blocks, text);
            } else {
                blocks.push(MdBlock::Bullet {
                    text: text.trim().to_string(),
                    checked,
                });
            }
            i += 1;
            continue;
        }

        // Numbered list item (inline badges/images stay inline!)
        if let Some((marker, text)) = parse_numbered(trimmed) {
            blocks.push(MdBlock::Numbered {
                marker,
                text: text.trim().to_string(),
            });
            i += 1;
            continue;
        }

        // GFM pipe table
        if let Some((table, next_i)) = parse_table_at(&lines, i) {
            blocks.push(MdBlock::Table(table));
            i = next_i;
            continue;
        }

        // Standalone image line (only images, no prose) -> full block image with Expand lightbox
        if is_image_only_line(trimmed) {
            push_image_blocks(&mut blocks, trimmed);
            i += 1;
            continue;
        }

        // Paragraph: join consecutive plain lines
        let mut para = vec![trimmed];
        i += 1;
        while i < lines.len() {
            let next = lines[i].trim();
            if next.is_empty()
                || next.starts_with("```")
                || next.starts_with('>')
                || is_rule(next)
                || parse_heading(next).is_some()
                || parse_bullet(next).is_some()
                || parse_numbered(next).is_some()
                || is_table_start(&lines, i)
                || is_image_only_line(next)
            {
                break;
            }
            para.push(next);
            i += 1;
        }
        blocks.push(MdBlock::Paragraph(para.join(" ")));
    }

    blocks
}

/// Splits a GFM table row into trimmed cells, respecting `\|` escapes and backtick code spans.
fn split_table_row(line: &str) -> Vec<String> {
    let mut s = line.trim();
    if let Some(rest) = s.strip_prefix('|') {
        s = rest;
    }
    // Strip a single unescaped trailing `|`
    if s.ends_with('|') {
        let mut backslashes = 0usize;
        for b in s[..s.len() - 1].bytes().rev() {
            if b == b'\\' {
                backslashes += 1;
            } else {
                break;
            }
        }
        if backslashes.is_multiple_of(2) {
            s = &s[..s.len() - 1];
        }
    }

    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    let mut in_code = false;
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if !in_code && chars.peek() == Some(&'|') => {
                chars.next();
                cur.push('|');
            }
            '`' => {
                in_code = !in_code;
                cur.push('`');
            }
            '|' if !in_code => {
                cells.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

fn parse_table_separator(line: &str) -> Option<Vec<TableAlign>> {
    let t = line.trim();
    if !t.contains('|') {
        return None;
    }
    let cells = split_table_row(t);
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in cells {
        let c = cell.trim();
        if c.is_empty() {
            return None;
        }
        let left = c.starts_with(':');
        let right = c.ends_with(':');
        let inner = c
            .strip_prefix(':')
            .unwrap_or(c)
            .strip_suffix(':')
            .unwrap_or(c.strip_prefix(':').unwrap_or(c));
        if inner.is_empty() || !inner.chars().all(|ch| ch == '-') {
            return None;
        }
        let align = match (left, right) {
            (true, true) => TableAlign::Center,
            (false, true) => TableAlign::Right,
            _ => TableAlign::Left,
        };
        aligns.push(align);
    }
    Some(aligns)
}

fn is_table_start(lines: &[&str], i: usize) -> bool {
    if i + 1 >= lines.len() {
        return false;
    }
    let hdr = lines[i].trim();
    if !hdr.contains('|')
        || hdr.starts_with("```")
        || hdr.starts_with('>')
        || parse_heading(hdr).is_some()
    {
        return false;
    }
    let Some(aligns) = parse_table_separator(lines[i + 1]) else {
        return false;
    };
    let headers = split_table_row(hdr);
    !headers.is_empty()
        && !aligns.is_empty()
        && (headers.len() == aligns.len() || hdr.starts_with('|'))
}

fn parse_table_at(lines: &[&str], start: usize) -> Option<(MdTable, usize)> {
    if !is_table_start(lines, start) {
        return None;
    }
    let mut headers = split_table_row(lines[start]);
    let mut alignments = parse_table_separator(lines[start + 1])?;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut j = start + 2;
    while j < lines.len() {
        let next = lines[j].trim();
        if next.is_empty()
            || !next.contains('|')
            || next.starts_with("```")
            || next.starts_with('>')
            || is_rule(next)
            || parse_heading(next).is_some()
        {
            break;
        }
        rows.push(split_table_row(next));
        j += 1;
    }

    let ncol = headers
        .len()
        .max(alignments.len())
        .max(rows.iter().map(|r| r.len()).max().unwrap_or(0));
    headers.resize(ncol, String::new());
    alignments.resize(ncol, TableAlign::Left);
    for r in &mut rows {
        r.resize(ncol, String::new());
    }

    Some((
        MdTable {
            headers,
            alignments,
            rows,
        },
        j,
    ))
}

fn is_image_only_line(line: &str) -> bool {
    let imgs = find_images(line);
    if imgs.is_empty() {
        return false;
    }
    let mut pos = 0;
    for r in &imgs {
        if r.start > pos && !line[pos..r.start].trim().is_empty() {
            return false;
        }
        pos = r.end;
    }
    line[pos..].trim().is_empty()
}

fn push_image_blocks(blocks: &mut Vec<MdBlock>, line: &str) {
    for r in find_images(line) {
        if is_bot_action_image(&r.alt, &r.url) {
            continue;
        }
        blocks.push(MdBlock::Image {
            url: r.url,
            alt: r.alt,
            width: r.width,
        });
    }
}

fn is_rule(s: &str) -> bool {
    let stripped: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    stripped.len() >= 3
        && (stripped.chars().all(|c| c == '-')
            || stripped.chars().all(|c| c == '*')
            || stripped.chars().all(|c| c == '_'))
}

fn parse_heading(s: &str) -> Option<(u8, &str)> {
    let hashes = s.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &s[hashes..];
        if let Some(after_space) = rest.strip_prefix(' ') {
            return Some((hashes as u8, after_space.trim()));
        }
    }
    None
}

fn parse_bullet(s: &str) -> Option<(Option<bool>, &str)> {
    let rest = s
        .strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("+ "))?;
    if let Some(t) = rest
        .strip_prefix("[x] ")
        .or_else(|| rest.strip_prefix("[X] "))
    {
        return Some((Some(true), t));
    }
    if let Some(t) = rest.strip_prefix("[ ] ") {
        return Some((Some(false), t));
    }
    Some((None, rest))
}

fn parse_numbered(s: &str) -> Option<(String, &str)> {
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && digits <= 4 {
        let rest = &s[digits..];
        if let Some(after) = rest.strip_prefix(". ") {
            return Some((format!("{}.", &s[..digits]), after));
        }
    }
    None
}

/// Parses inline markdown (`code`, `**bold**`, `*italic*`, `[label](url)`, `![alt](url)`, `<img ...>`).
pub fn parse_inline(text: &str) -> Vec<InlineSpan> {
    let imgs = find_images(text);
    if !imgs.is_empty() {
        let mut out = Vec::new();
        let mut pos = 0;
        for r in imgs {
            if r.start > pos {
                out.extend(parse_inline_no_images(&text[pos..r.start]));
            }
            if !is_bot_action_image(&r.alt, &r.url) {
                out.push(InlineSpan::Image {
                    url: r.url,
                    alt: r.alt,
                    width: r.width,
                });
            }
            pos = r.end;
        }
        if pos < text.len() {
            out.extend(parse_inline_no_images(&text[pos..]));
        }
        return out;
    }
    parse_inline_no_images(text)
}

/// Splits `inner` (inside `**...**` or `*...*`) on inline backtick code spans so
/// `` **`Foo`** `` renders as bold code instead of literal backticks.
fn push_styled_with_code(
    out: &mut Vec<InlineSpan>,
    inner: &str,
    as_text: impl Fn(String) -> InlineSpan,
    as_code: impl Fn(String) -> InlineSpan,
) {
    let mut rest = inner;
    while let Some(open) = rest.find('`') {
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find('`') {
            if open > 0 {
                out.push(as_text(rest[..open].to_string()));
            }
            out.push(as_code(after_open[..close].to_string()));
            rest = &after_open[close + 1..];
        } else {
            break;
        }
    }
    if !rest.is_empty() {
        out.push(as_text(rest.to_string()));
    }
}

fn parse_inline_no_images(text: &str) -> Vec<InlineSpan> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut plain_start = 0;

    let flush_plain = |out: &mut Vec<InlineSpan>, start: usize, end: usize| {
        if end > start {
            out.push(InlineSpan::Text(text[start..end].to_string()));
        }
    };

    while i < bytes.len() {
        match bytes[i] {
            b'`' => {
                if let Some(rel_end) = text[i + 1..].find('`') {
                    flush_plain(&mut out, plain_start, i);
                    out.push(InlineSpan::Code(text[i + 1..i + 1 + rel_end].to_string()));
                    i = i + 1 + rel_end + 1;
                    plain_start = i;
                    continue;
                }
            }
            b'*' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                if let Some(rel_end) = text[i + 2..].find("**")
                    && rel_end > 0
                {
                    flush_plain(&mut out, plain_start, i);
                    push_styled_with_code(
                        &mut out,
                        &text[i + 2..i + 2 + rel_end],
                        InlineSpan::Bold,
                        InlineSpan::BoldCode,
                    );
                    i = i + 2 + rel_end + 2;
                    plain_start = i;
                    continue;
                }
            }
            b'*' => {
                if let Some(rel_end) = text[i + 1..].find('*')
                    && rel_end > 0
                {
                    flush_plain(&mut out, plain_start, i);
                    push_styled_with_code(
                        &mut out,
                        &text[i + 1..i + 1 + rel_end],
                        InlineSpan::Italic,
                        InlineSpan::Code,
                    );
                    i = i + 1 + rel_end + 1;
                    plain_start = i;
                    continue;
                }
            }
            b'[' => {
                if let Some(close_br) = text[i + 1..].find(']') {
                    let after_br = i + 1 + close_br + 1;
                    if after_br < bytes.len()
                        && bytes[after_br] == b'('
                        && let Some(close_par) = text[after_br + 1..].find(')')
                    {
                        flush_plain(&mut out, plain_start, i);
                        let raw_label = &text[i + 1..i + 1 + close_br];
                        let label = raw_label
                            .strip_prefix('`')
                            .and_then(|s| s.strip_suffix('`'))
                            .unwrap_or(raw_label)
                            .to_string();
                        let url = text[after_br + 1..after_br + 1 + close_par].to_string();
                        out.push(InlineSpan::Link { label, url });
                        i = after_br + 1 + close_par + 1;
                        plain_start = i;
                        continue;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }

    flush_plain(&mut out, plain_start, text.len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_markdown_blocks() {
        let md = "## Summary\nHello `world`.\n\n- [x] Done\n- [ ] Todo\n\n![img](demo:memory)\n\n```go\nfmt.Println(1)\n```";
        let blocks = parse_markdown(md);
        assert_eq!(blocks.len(), 6);
        assert!(matches!(&blocks[0], MdBlock::Heading { level: 2, text } if text == "Summary"));
        assert!(matches!(&blocks[1], MdBlock::Paragraph(p) if p == "Hello `world`."));
        assert!(matches!(
            &blocks[2],
            MdBlock::Bullet {
                checked: Some(true),
                ..
            }
        ));
        assert!(matches!(
            &blocks[3],
            MdBlock::Bullet {
                checked: Some(false),
                ..
            }
        ));
        assert!(matches!(&blocks[4], MdBlock::Image { url, .. } if url == "demo:memory"));
        assert!(matches!(&blocks[5], MdBlock::CodeBlock { lang, .. } if lang == "go"));
    }

    #[test]
    fn test_parse_inline() {
        let spans = parse_inline("Use `foo` and **bar** via [docs](https://x.io)");
        assert_eq!(spans.len(), 6);
        assert_eq!(spans[1], InlineSpan::Code("foo".into()));
        assert_eq!(spans[3], InlineSpan::Bold("bar".into()));
        assert_eq!(
            spans[5],
            InlineSpan::Link {
                label: "docs".into(),
                url: "https://x.io".into()
            }
        );

        let nested = parse_inline(
            "**`AdaptiveAudioLevel`** and **see `bar` now** and [`baz`](https://x.io)",
        );
        assert_eq!(
            nested,
            vec![
                InlineSpan::BoldCode("AdaptiveAudioLevel".into()),
                InlineSpan::Text(" and ".into()),
                InlineSpan::Bold("see ".into()),
                InlineSpan::BoldCode("bar".into()),
                InlineSpan::Bold(" now".into()),
                InlineSpan::Text(" and ".into()),
                InlineSpan::Link {
                    label: "baz".into(),
                    url: "https://x.io".into(),
                },
            ]
        );
    }

    #[test]
    fn test_parse_markdown_and_inline_cached() {
        let md = "## Summary\nHello **world**.\n\n![img](demo:memory)";
        let a = parse_markdown_cached(md);
        let b = parse_markdown_cached(md);
        assert!(Arc::ptr_eq(&a, &b));
        assert!(a.has_images);
        assert_eq!(a.blocks.len(), 3);

        let ia = parse_inline_cached("Hello **world**");
        let ib = parse_inline_cached("Hello **world**");
        assert!(Arc::ptr_eq(&ia, &ib));
        assert_eq!(ia.len(), 2);
    }

    #[test]
    fn test_greptile_summary_html_and_inline_badges() {
        let raw = r#"<!-- greptile_summary -->
<h2>Confidence Score: 0/5<a href="https://app.greptile.com/api/retrigger?id=1"><picture><source media="(prefers-color-scheme: dark)" srcset="https://greptile-static-assets.s3.amazonaws.com/badges/RetriggerDark.svg?v=2"><source media="(prefers-color-scheme: light)" srcset="https://greptile-static-assets.s3.amazonaws.com/badges/Retrigger.svg?v=2"><img alt="Retrigger" src="https://greptile-static-assets.s3.amazonaws.com/badges/Retrigger.svg?v=2" align="right"></picture></a><a href="https://app.greptile.com/-/switch-tenant?tenant=acme"><picture><source media="(prefers-color-scheme: dark)" srcset="https://greptile-static-assets.s3.amazonaws.com/badges/ViewInGreptileDark.svg?v=2"><img alt="View in Greptile" src="https://greptile-static-assets.s3.amazonaws.com/badges/ViewInGreptile.svg?v=2" align="right"></picture></a></h2>

<h2>Findings<a href="https://app.greptile.com/ide/claude-code?prompt=abc"><picture><source media="(prefers-color-scheme: dark)" srcset="https://greptile-static-assets.s3.amazonaws.com/badges/FixAllInClaudeDark.svg?v=7"><img alt="Fix All in Claude Code" src="https://greptile-static-assets.s3.amazonaws.com/badges/FixAllInClaude.svg?v=7" align="right"></picture></a></h2>

[![Fix in Cursor](https://cursor.com/open-in-cursor.svg)](https://cursor.com/open?data=xyz)

1. <img alt="P1" src="https://greptile-static-assets.s3.amazonaws.com/badges/p1.svg?v=9" align="top">&nbsp;<img alt="Security" src="https://greptile-static-assets.s3.amazonaws.com/badges/Security.svg?v=2" align="top">&nbsp;**Retry skips error check** <a href="https://github.com/acme/app/pull/42#discussion_r123456">▶</a>

<details open><summary><h3>Summary</h3></summary>

Adds opt-in streaming preview.
</details>"#;
        let blocks = parse_markdown_with_theme(raw, true);
        // Bot action control buttons (Retrigger, View in Greptile, Fix All in Claude Code, Fix in Cursor) are stripped
        assert!(
            matches!(&blocks[0], MdBlock::Heading { level: 2, text } if text == "Confidence Score: 0/5"),
            "got {:?}",
            blocks[0]
        );
        assert!(
            matches!(&blocks[1], MdBlock::Heading { level: 2, text } if text == "Findings"),
            "got {:?}",
            blocks[1]
        );
        if let MdBlock::Numbered { marker, text } = &blocks[2] {
            assert_eq!(marker, "1.");
            assert!(!text.contains("&nbsp;"));
            assert!(!text.contains("<a "));
            let spans = parse_inline(text);
            assert!(spans.iter().any(|s| matches!(s, InlineSpan::Image { alt, url, .. } if alt == "P1" && url.contains("p1.svg?v=9"))));
            assert!(spans.iter().any(|s| matches!(s, InlineSpan::Image { alt, url, .. } if alt == "Security" && url.contains("Security.svg?v=2"))));
            assert!(
                spans
                    .iter()
                    .any(|s| matches!(s, InlineSpan::Bold(b) if b == "Retry skips error check"))
            );
            assert!(
                spans
                    .iter()
                    .any(|s| matches!(s, InlineSpan::Link { label, .. } if label == "▶"))
            );
        } else {
            panic!("expected numbered block at index 2, got {:?}", blocks);
        }
        assert!(matches!(&blocks[3], MdBlock::Heading { level: 3, text } if text == "Summary"));
        assert!(
            matches!(&blocks[4], MdBlock::Paragraph(p) if p == "Adds opt-in streaming preview.")
        );
    }

    #[test]
    fn br_with_attributes_is_a_line_break() {
        let blocks = parse_markdown(
            r#"<h3>Confidence Score: 5/5<br clear="all"></h3>

Safe to merge.<br clear="all"/>

### Files<br clear="all">

| a | b |
|---|---|
| one<BR CLEAR="all">two | x |"#,
        );
        assert_eq!(blocks.len(), 4, "got {blocks:?}");
        assert!(
            matches!(&blocks[0], MdBlock::Heading { level: 3, text } if text == "Confidence Score: 5/5")
        );
        assert!(matches!(&blocks[1], MdBlock::Paragraph(p) if p == "Safe to merge."));
        assert!(matches!(&blocks[2], MdBlock::Heading { level: 3, text } if text == "Files"));
        assert!(matches!(&blocks[3], MdBlock::Table(t) if t.rows[0][0] == "one\u{2028}two"));
    }

    #[test]
    fn test_gfm_tables_alignments_escapes_br_and_html_tables() {
        let md = r#"Intro paragraph right before table
| | Take | Before | After | Change |
|---|---|:---:|---:|---:|
| Device A | First take | 2,085 ms | 2,088 ms | 0% |
| | Repeat | 977 ms | 839 ms | -14% |

Key | Value
---|---
`a | b` | line 1<br>line 2 with \| pipe

<table>
  <thead><tr><th>Before</th><th align="right">After</th></tr></thead>
  <tbody><tr><td>![before](demo:memory)</td><td>![after](demo:landing)</td></tr></tbody>
</table>"#;
        let blocks = parse_markdown(md);
        assert_eq!(blocks.len(), 4, "got {:?}", blocks);
        assert!(
            matches!(&blocks[0], MdBlock::Paragraph(p) if p == "Intro paragraph right before table")
        );

        if let MdBlock::Table(t) = &blocks[1] {
            assert_eq!(t.headers, vec!["", "Take", "Before", "After", "Change"]);
            assert_eq!(
                t.alignments,
                vec![
                    TableAlign::Left,
                    TableAlign::Left,
                    TableAlign::Center,
                    TableAlign::Right,
                    TableAlign::Right,
                ]
            );
            assert_eq!(t.rows.len(), 2);
            assert_eq!(t.rows[0][0], "Device A");
            assert_eq!(t.rows[1][0], "");
            assert_eq!(t.rows[1][4], "-14%");
        } else {
            panic!("expected Table at 1, got {:?}", blocks[1]);
        }

        if let MdBlock::Table(t) = &blocks[2] {
            assert_eq!(t.headers, vec!["Key", "Value"]);
            assert_eq!(t.rows[0][0], "`a | b`");
            assert_eq!(t.rows[0][1], "line 1\u{2028}line 2 with | pipe");
        } else {
            panic!("expected Table at 2, got {:?}", blocks[2]);
        }

        if let MdBlock::Table(t) = &blocks[3] {
            assert_eq!(t.headers, vec!["Before", "After"]);
            assert_eq!(t.alignments, vec![TableAlign::Left, TableAlign::Right]);
            assert_eq!(t.rows[0][0], "![before](demo:memory)");
            assert_eq!(t.rows[0][1], "![after](demo:landing)");
        } else {
            panic!("expected HTML Table at 3, got {:?}", blocks[3]);
        }
    }

    #[test]
    fn test_decode_html_entities_no_double_decode() {
        assert_eq!(decode_html_entities("&amp;lt;div&amp;gt;"), "&lt;div&gt;");
        assert_eq!(decode_html_entities("a &amp; b &lt; c"), "a & b < c");
    }
}
