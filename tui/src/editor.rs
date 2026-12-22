//! Text editing with a cursor, shared by the comment and feedback dialogs.

use crate::ansi;
use crate::term::Key;
use crate::ui;

#[derive(Default)]
pub struct Editor {
    pub buf: Vec<char>,
    /// Cursor, as an index into `buf`.
    pub pos: usize,
}

impl Editor {
    /// The text with the cursor at its end.
    pub fn new(text: &str) -> Editor {
        let buf: Vec<char> = text.chars().collect();
        Editor {
            pos: buf.len(),
            buf,
        }
    }

    pub fn text(&self) -> String {
        self.buf.iter().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn insert(&mut self, s: &str) {
        let chars: Vec<char> = s.chars().collect();
        let n = chars.len();
        self.buf.splice(self.pos..self.pos, chars);
        self.pos += n;
    }

    fn delete_back_to(&mut self, from: usize) {
        self.buf.drain(from..self.pos);
        self.pos = from;
    }

    fn line_start(&self, mut p: usize) -> usize {
        while p > 0 && self.buf[p - 1] != '\n' {
            p -= 1;
        }
        p
    }

    fn line_end(&self, mut p: usize) -> usize {
        while p < self.buf.len() && self.buf[p] != '\n' {
            p += 1;
        }
        p
    }

    fn word_left(&self) -> usize {
        let mut p = self.pos;
        while p > 0 && self.buf[p - 1].is_whitespace() {
            p -= 1;
        }
        while p > 0 && !self.buf[p - 1].is_whitespace() {
            p -= 1;
        }
        p
    }

    fn word_right(&self) -> usize {
        let mut p = self.pos;
        while p < self.buf.len() && self.buf[p].is_whitespace() {
            p += 1;
        }
        while p < self.buf.len() && !self.buf[p].is_whitespace() {
            p += 1;
        }
        p
    }

    /// Moves a line up or down, keeping the column.
    fn move_line(&mut self, down: bool) {
        let start = self.line_start(self.pos);
        let col = self.pos - start;
        self.pos = if down {
            let end = self.line_end(self.pos);
            if end == self.buf.len() {
                end
            } else {
                (end + 1 + col).min(self.line_end(end + 1))
            }
        } else if start == 0 {
            0
        } else {
            (self.line_start(start - 1) + col).min(start - 1)
        };
    }

    pub fn edit(&mut self, key: &Key) {
        match key.name.as_str() {
            "enter" | "ctrl+j" => self.insert("\n"),
            "backspace" | "ctrl+h" if self.pos > 0 => self.delete_back_to(self.pos - 1),
            "delete" | "ctrl+d" if self.pos < self.buf.len() => {
                self.buf.remove(self.pos);
            }
            "alt+backspace" | "ctrl+w" => self.delete_back_to(self.word_left()),
            // cmd+backspace in most macOS terminals.
            "ctrl+u" => self.delete_back_to(self.line_start(self.pos)),
            "left" | "ctrl+b" => self.pos = self.pos.saturating_sub(1),
            "right" | "ctrl+f" => self.pos = (self.pos + 1).min(self.buf.len()),
            "alt+left" | "alt+b" => self.pos = self.word_left(),
            "alt+right" | "alt+f" => self.pos = self.word_right(),
            "home" | "ctrl+a" => self.pos = self.line_start(self.pos),
            "end" | "ctrl+e" => self.pos = self.line_end(self.pos),
            "up" => self.move_line(false),
            "down" => self.move_line(true),
            _ => {
                if let Some(t) = &key.text {
                    self.insert(&t.replace('\t', "    "));
                }
            }
        }
    }

    /// The text wrapped to `width`, with the cursor drawn as a block while
    /// `focused`, and the line the cursor is on.
    pub fn lines(&self, width: usize, focused: bool) -> (Vec<String>, usize) {
        let text = ui::text();
        let block = |s: &str| {
            if focused {
                format!("\x1b[7m{s}\x1b[0m")
            } else {
                text.render(s)
            }
        };
        let mut out = Vec::new();
        let mut line = String::new();
        let mut col = 0;
        let mut cursor_line = 0;
        // Measured per cluster so wide characters and joined emoji wrap correctly.
        let all = self.text();
        let mut at = 0;
        for p in ansi::pieces(&all) {
            let ansi::Piece::Text(g, w) = p else { continue };
            let n = g.chars().count();
            let here = (at..at + n).contains(&self.pos);
            at += n;
            if g == "\n" {
                if here {
                    cursor_line = out.len();
                    line += &block(" ");
                }
                out.push(std::mem::take(&mut line));
                col = 0;
                continue;
            }
            if col + w > width {
                out.push(std::mem::take(&mut line));
                col = 0;
            }
            if here {
                cursor_line = out.len();
                line += &block(g);
            } else {
                text.push(&mut line, g);
            }
            col += w;
        }
        if self.pos == self.buf.len() {
            if col >= width {
                out.push(std::mem::take(&mut line));
            }
            cursor_line = out.len();
            line += &block(" ");
        }
        out.push(line);
        (out, cursor_line)
    }
}
