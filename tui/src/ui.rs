//! Shared pieces of the interface: cards, chips, buttons and the list's fixed colors.

use crate::ansi;
use crate::style::{Color, Painter, bold, fg, idx, rounded_box, sty};
use crate::theme::theme;

pub const NONE: Color = Color::None;

// The list predates the GitHub palette and uses fixed 256-palette colors.
pub fn green() -> &'static Painter {
    fg(idx(78))
}
pub fn red() -> &'static Painter {
    fg(idx(196))
}
pub fn orange() -> &'static Painter {
    fg(idx(214))
}
pub fn path() -> &'static Painter {
    fg(idx(117))
}
pub fn meta() -> &'static Painter {
    fg(idx(241))
}
pub fn yellow_bold() -> &'static Painter {
    bold(idx(220))
}
pub fn text() -> &'static Painter {
    fg(theme().text)
}
pub fn text_bold() -> &'static Painter {
    bold(theme().text)
}
pub fn muted() -> &'static Painter {
    fg(theme().muted)
}

/// A small filled label, like GitHub's counters and branch names.
pub fn chip(s: &str, fg: Color, bg: Color) -> String {
    sty(fg, bg, false, false).render(&format!(" {s} "))
}

/// Places `right` at the end of a `width`-wide line, dropping it if it won't fit.
pub fn right_align(left: &str, right: &str, width: usize) -> String {
    let used = ansi::width(left) + ansi::width(right);
    if used + 2 > width {
        return ansi::fit(left, width);
    }
    format!("{left}{}{right}", ansi::spaces(width - used))
}

/// An action's result as a colored pill.
pub fn banner(s: &str) -> String {
    let (f, b) = if s.starts_with("Error") {
        (idx(15), idx(160))
    } else {
        (idx(16), idx(35))
    };
    sty(f, b, true, false).render(&format!(" {s} "))
}

/// " key " as a filled button followed by its label.
pub fn button(key: &str, color: Color, label: &str) -> String {
    let cap = sty(idx(16), color, true, false).render(&format!(" {key} "));
    format!("{cap} {}", text().render(label))
}

pub fn cancel_button(label: &str) -> String {
    format!(
        "{} {}",
        chip("esc", theme().text, theme().chip_bg),
        muted().render(label)
    )
}

/// A dialog's bottom row; the hint goes when there's no room for it.
pub fn button_row(primary: String, cancel: &str, hint: &str, width: usize) -> String {
    let row = format!("{primary}    {}", cancel_button(cancel));
    let full = format!("{row}    {}", muted().render(hint));
    if !hint.is_empty() && ansi::width(&full) <= width {
        full
    } else {
        row
    }
}

/// A dialog frame around content `width` cells wide.
pub fn dialog(lines: &[String], border: Color, width: usize) -> Vec<String> {
    rounded_box(lines, border, 1, 3, Some(width + 6))
}

/// GitHub's comment box: a header row over a padded body.
pub fn header_card(
    left: &str,
    right: &str,
    body: &[String],
    width: usize,
    border: Color,
) -> Vec<String> {
    let bs = fg(border);
    let side = bs.render("│");
    let inner = width.saturating_sub(2);
    let rule = "─".repeat(inner);
    let row = |s: &str| format!("{side} {} {side}", ansi::fit(s, inner.saturating_sub(2)));
    let mut out = Vec::with_capacity(body.len() + 4);
    out.push(bs.render(&format!("╭{rule}╮")));
    out.push(row(&right_align(left, right, inner.saturating_sub(2))));
    if !body.is_empty() {
        out.push(bs.render(&format!("├{rule}┤")));
        out.extend(body.iter().map(|l| row(l)));
    }
    out.push(bs.render(&format!("╰{rule}╯")));
    out
}

/// Plain text broken at spaces; a word longer than a line is cut.
pub fn wrap(s: &str, width: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    for word in s.split_whitespace() {
        let mut word = word.to_string();
        let used = out.last().map_or(0, |l| ansi::width(l));
        if used > 0 && used + 1 + ansi::width(&word) > width {
            out.push(String::new());
        } else if used > 0 {
            word.insert(0, ' ');
        }
        while ansi::width(&word) > width {
            let head = ansi::truncate(&word, width, "");
            word = ansi::drop_left(&word, width);
            if let Some(l) = out.last_mut() {
                *l = head;
            }
            out.push(String::new());
        }
        if let Some(l) = out.last_mut() {
            l.push_str(&word);
        }
    }
    out
}

/// Draws `front` centered over `back`, which dims to plain text.
pub fn overlay(back: Vec<String>, front: &[String], width: usize, height: usize) -> Vec<String> {
    let y = height.saturating_sub(front.len()) / 2;
    overlay_at(back, front, width, height, y)
}

pub fn overlay_at(
    mut back: Vec<String>,
    front: &[String],
    width: usize,
    height: usize,
    y: usize,
) -> Vec<String> {
    let dim = fg(idx(238));
    if back.len() < height {
        back.resize(height, String::new());
    }
    let fw = front.iter().map(|l| ansi::width(l)).max().unwrap_or(0);
    let x = width.saturating_sub(fw) / 2;
    for (i, line) in back.iter_mut().enumerate() {
        let mut plain = ansi::strip(line).into_owned();
        if plain.contains('\u{10EEEE}') {
            plain.clear(); // image cells mean nothing without their colors
        }
        *line = match i.checked_sub(y).and_then(|j| front.get(j)) {
            Some(f) => {
                let left = dim.render(&ansi::fit(&plain, x));
                let right = dim.render(&ansi::drop_left(&plain, x + fw));
                format!("{left}{f}{right}")
            }
            None => dim.render(&plain),
        };
    }
    back
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlays_center_over_dimmed_text() {
        let back = vec!["abcdefghij".to_string(); 5];
        let out = overlay(back, &["XX".into()], 10, 5);
        assert_eq!(ansi::strip(&out[2]), "abcdXXghij");
        assert_eq!(ansi::strip(&out[0]), "abcdefghij");
        assert!(out[0].contains("38;5;238"));
    }

    #[test]
    fn cards_keep_their_width() {
        let body = ["日本語 text".to_string(), "x".repeat(60)];
        for l in header_card("who", "when", &body, 30, idx(1)) {
            assert_eq!(ansi::width(&l), 30, "{l}");
        }
        assert_eq!(right_align("left", "right", 8), "left    ");
        assert_eq!(right_align("left", "right", 12), "left   right");
    }
}
