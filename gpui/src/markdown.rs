//! Lightweight GitHub-flavored markdown block & inline parser for PR descriptions and comments.

use crate::images::{clean_body, find_images};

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
    Italic(String),
    Link { label: String, url: String },
}

pub fn parse_markdown(raw: &str) -> Vec<MdBlock> {
    let cleaned = clean_body(raw);
    if cleaned.is_empty() {
        return Vec::new();
    }

    let mut blocks = Vec::new();
    let lines: Vec<&str> = cleaned.lines().collect();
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

        // Bullet / task list item
        if let Some((checked, text)) = parse_bullet(trimmed) {
            push_text_with_images(&mut blocks, text, |t| MdBlock::Bullet {
                text: t,
                checked,
            });
            i += 1;
            continue;
        }

        // Numbered list item
        if let Some((marker, text)) = parse_numbered(trimmed) {
            blocks.push(MdBlock::Numbered {
                marker,
                text: text.to_string(),
            });
            i += 1;
            continue;
        }

        // Standalone image line or paragraph containing images
        let imgs = find_images(line);
        if !imgs.is_empty() {
            push_text_with_images(&mut blocks, line, MdBlock::Paragraph);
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
                || !find_images(lines[i]).is_empty()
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

fn push_text_with_images<F: Fn(String) -> MdBlock>(blocks: &mut Vec<MdBlock>, line: &str, make: F) {
    let imgs = find_images(line);
    if imgs.is_empty() {
        let t = line.trim();
        if !t.is_empty() {
            blocks.push(make(t.to_string()));
        }
        return;
    }
    let mut pos = 0;
    for r in imgs {
        if r.start > pos {
            let before = line[pos..r.start].trim();
            if !before.is_empty() {
                blocks.push(make(before.to_string()));
            }
        }
        blocks.push(MdBlock::Image {
            url: r.url,
            alt: r.alt,
            width: r.width,
        });
        pos = r.end;
    }
    if pos < line.len() {
        let after = line[pos..].trim();
        if !after.is_empty() {
            blocks.push(MdBlock::Paragraph(after.to_string()));
        }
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
    if let Some(t) = rest.strip_prefix("[x] ").or_else(|| rest.strip_prefix("[X] ")) {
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

/// Parses inline markdown (`code`, `**bold**`, `*italic*`, `[label](url)`).
pub fn parse_inline(text: &str) -> Vec<InlineSpan> {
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
                    out.push(InlineSpan::Bold(text[i + 2..i + 2 + rel_end].to_string()));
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
                    out.push(InlineSpan::Italic(text[i + 1..i + 1 + rel_end].to_string()));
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
                        let label = text[i + 1..i + 1 + close_br].to_string();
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
        assert!(matches!(&blocks[2], MdBlock::Bullet { checked: Some(true), .. }));
        assert!(matches!(&blocks[3], MdBlock::Bullet { checked: Some(false), .. }));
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
    }
}
