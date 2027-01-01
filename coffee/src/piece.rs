//! Laid-out content: a `Piece` is one virtualized slice of a scroller, with everything in it placed.

use coffee::*;

use crate::app::{Act, SupApp, theme};
use crate::images::ImageState;
use crate::richtext::{Run, Span, Style, wrap};

#[derive(Clone, Debug)]
pub enum Prim {
    Text {
        x: f32,
        y: f32,
        line: f32,
        run: Run,
    },
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: Color,
        radius: [f32; 4],
        border: Option<Color>,
    },
    Image {
        key: String,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        /// Where it leads, if not to a closer look.
        link: Option<Act>,
    },
    /// Part of something wider than the page. All with one key move together.
    Scroll {
        key: String,
        x: f32,
        y: f32,
        w: f32,
        content: f32,
        inner: Piece,
    },
    /// One of GitHub's 16-unit icons, from its path.
    Glyph {
        path: String,
        x: f32,
        y: f32,
        w: f32,
        color: Color,
    },
    Icon {
        name: &'static str,
        x: f32,
        y: f32,
        size: f32,
        color: Color,
        act: Option<Act>,
    },
    Button {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        label: String,
        act: Act,
        look: Look,
    },
    Reply {
        thread: String,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// Nothing drawn but a wash under the pointer.
    Hit,
    Quiet,
    Outline,
    Primary,
    Off,
}

#[derive(Clone, Debug, Default)]
pub struct Piece {
    pub h: f32,
    pub prims: Vec<Prim>,
}

impl Piece {
    pub fn space(h: f32) -> Self {
        Self {
            h,
            prims: Vec::new(),
        }
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        self.prims.push(Prim::Rect {
            x,
            y,
            w,
            h,
            color,
            radius: [0.0; 4],
            border: None,
        });
    }

    pub fn round(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        color: Color,
        border: Option<Color>,
    ) {
        self.prims.push(Prim::Rect {
            x,
            y,
            w,
            h,
            color,
            radius: [r; 4],
            border,
        });
    }

    pub fn icon(&mut self, name: &'static str, x: f32, y: f32, size: f32, color: Color) {
        self.prims.push(Prim::Icon {
            name,
            x,
            y,
            size,
            color,
            act: None,
        });
    }

    pub fn button(&mut self, x: f32, y: f32, w: f32, h: f32, label: &str, look: Look, act: Act) {
        self.prims.push(Prim::Button {
            x,
            y,
            w,
            h,
            label: label.into(),
            act,
            look,
        });
    }

    /// One line of `spans`, cut with "…" at `max`. Returns where it ends.
    pub fn line(&mut self, x: f32, y: f32, line: f32, max: f32, spans: &[Span]) -> f32 {
        let mut at = x;
        for s in spans {
            let left = x + max - at;
            if left <= 4.0 {
                break;
            }
            let text = crate::richtext::fit(&s.text, &s.style, left);
            let w = crate::richtext::advance(&text, &s.style);
            let cut = text != s.text;
            let run = Run {
                x: 0.0,
                w,
                text,
                style: s.style,
                link: s.link.clone(),
            };
            self.prims.push(Prim::Text {
                x: at,
                y,
                line,
                run,
            });
            at += w;
            if cut {
                break;
            }
        }
        at
    }

    /// One line whose right edge is at `x`. Returns where it starts.
    pub fn line_end(&mut self, x: f32, y: f32, line: f32, spans: &[Span]) -> f32 {
        let w: f32 = spans
            .iter()
            .map(|s| crate::richtext::advance(&s.text, &s.style))
            .sum();
        self.line(x - w, y, line, w + 1.0, spans);
        x - w
    }

    pub fn shift(&mut self, dx: f32, dy: f32) {
        for p in &mut self.prims {
            let (x, y) = match p {
                Prim::Text { x, y, .. }
                | Prim::Rect { x, y, .. }
                | Prim::Image { x, y, .. }
                | Prim::Scroll { x, y, .. }
                | Prim::Glyph { x, y, .. }
                | Prim::Icon { x, y, .. }
                | Prim::Button { x, y, .. }
                | Prim::Reply { x, y, .. } => (x, y),
            };
            *x += dx;
            *y += dy;
        }
    }

    /// `pieces` stacked into one.
    pub fn joined(pieces: Vec<Piece>) -> Piece {
        let mut out = Piece::default();
        for mut p in pieces {
            p.shift(0.0, out.h);
            out.h += p.h;
            out.prims.append(&mut p.prims);
        }
        out
    }

    /// The pictures in it.
    pub fn images(&self) -> impl Iterator<Item = &str> {
        self.prims.iter().filter_map(|p| match p {
            Prim::Image { key, .. } => Some(key.as_str()),
            _ => None,
        })
    }

    /// The words in it, for search.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for p in &self.prims {
            match p {
                Prim::Text { run, .. } => out.push_str(&run.text),
                Prim::Scroll { inner, .. } => out.push_str(&inner.text()),
                _ => {}
            }
        }
        out
    }
}

/// `spans` wrapped to `width`, one piece a line.
pub fn paragraph(spans: &[Span], x: f32, width: f32, line: f32) -> Vec<Piece> {
    let pad = 2.0;
    let lines = wrap(spans, width);
    lines
        .into_iter()
        .map(|runs| {
            let mut p = Piece::space(line);
            for run in runs {
                if let Some(bg) = run.style.bg {
                    p.round(
                        x + run.x - 1.0,
                        pad / 2.0,
                        run.w + 2.0,
                        line - pad,
                        0.0,
                        bg,
                        None,
                    );
                }
                p.prims.push(Prim::Text {
                    x: x + run.x,
                    y: 0.0,
                    line,
                    run,
                });
            }
            p
        })
        .collect()
}

pub fn text_node(x: f32, y: f32, line: f32, run: &Run) -> Node {
    let s = run.style;
    let mut n = text(&run.text)
        .absolute()
        .left(x)
        .top(y)
        .w(run.w + 6.0)
        .h(line)
        .lines(1)
        .size(s.size)
        .weight(s.weight)
        .font(s.font)
        .line_height(line / s.size)
        .color(s.color);
    if s.italic {
        n = n.italic();
    }
    if let Some(act) = run.link.clone() {
        let bright = theme().text_bright;
        n = n.w(run.w + 1.0);
        if !matches!(act, Act::Flip(_)) {
            n = n.border_b(1.0, s.color.alpha(0.35));
        }
        n = n
            .cursor(Cursor::Pointer)
            .hover(move |n| n.color(bright))
            .on_click(move |this: &mut SupApp, _, cx| this.run(act.clone(), cx));
    }
    n
}

/// What Find is looking for on the open tab, and its colour on row `i`.
pub struct Mark {
    want: String,
    pub color: Color,
}

impl Mark {
    pub fn of(app: &SupApp, i: usize) -> Option<Self> {
        let s = app.open()?.search.as_ref().filter(|s| !s.hits.is_empty())?;
        let on = s.hits.get(s.at) == Some(&i);
        Some(Self {
            want: s.text.trim().to_ascii_lowercase(),
            color: theme().amber.alpha(if on { 0.55 } else { 0.22 }),
        })
    }

    /// The byte ranges of `s` that match.
    pub fn ranges(&self, s: &str) -> Vec<(usize, usize)> {
        // ASCII folding keeps every byte where it was.
        let low = s.to_ascii_lowercase();
        low.match_indices(&self.want)
            .map(|(at, m)| (at, at + m.len()))
            .collect()
    }
}

pub fn draw(app: &SupApp, p: &Piece) -> Node {
    draw_marked(app, p, None)
}

pub fn draw_marked(app: &SupApp, p: &Piece, mark: Option<&Mark>) -> Node {
    let t = theme();
    let mut out = stack().size_full();
    for prim in &p.prims {
        if let (Some(m), Prim::Text { x, y, line, run }) = (mark, prim) {
            let w = |s: &str| crate::richtext::advance(s, &run.style);
            for (a, b) in m.ranges(&run.text) {
                let from = w(&run.text[..a]);
                let n = stack()
                    .absolute()
                    .left(*x + from)
                    .top(*y + 2.0)
                    .w(w(&run.text[..b]) - from)
                    .h(*line - 4.0);
                out = out.child(n.rounded(2).bg(m.color));
            }
        }
        out = out.child(match prim {
            Prim::Text { x, y, line, run } => text_node(*x, *y, *line, run),
            Prim::Rect {
                x,
                y,
                w,
                h,
                color,
                radius,
                border,
            } => {
                let r = radius;
                stack()
                    .absolute()
                    .left(*x)
                    .top(*y)
                    .w(*w)
                    .h(*h)
                    .bg(*color)
                    .corners(r[0], r[1], r[2], r[3])
                    .when(border.is_some(), |n| n.border(1.0, border.unwrap()))
            }
            Prim::Scroll {
                key,
                x,
                y,
                w,
                content,
                inner,
            } => stack()
                .key(key.clone())
                .absolute()
                .left(*x)
                .top(*y)
                .w(*w)
                .h(inner.h)
                .scroll_x()
                .child(
                    stack()
                        .w(*content)
                        .h(inner.h)
                        .shrink(0.0)
                        .child(draw_marked(app, inner, mark)),
                ),
            Prim::Glyph {
                path,
                x,
                y,
                w,
                color,
            } => image(&crate::images::glyph(path))
                .tint(*color)
                .contain()
                .absolute()
                .left(*x)
                .top(*y)
                .w(*w)
                .h(*w),
            Prim::Image {
                key,
                x,
                y,
                w,
                h,
                radius,
                link,
            } => {
                let act = link.clone().unwrap_or_else(|| Act::Image(key.clone()));
                let frame = stack().absolute().left(*x).top(*y).w(*w).h(*h);
                match app.images.get(key) {
                    Some(ImageState::Ready(pic)) => frame
                        .cursor(if link.is_some() {
                            Cursor::Pointer
                        } else {
                            Cursor::ZoomIn
                        })
                        .on_click(move |this: &mut SupApp, _, cx| this.run(act.clone(), cx))
                        .child(image(&pic.pixels).size_full().stretch().rounded(*radius)),
                    _ => frame.bg(t.surface).rounded(6),
                }
            }
            Prim::Icon {
                name,
                x,
                y,
                size,
                color,
                act,
            } => {
                let n = symbol(name)
                    .absolute()
                    .left(*x)
                    .top(*y)
                    .size(*size)
                    .color(*color);
                match act.clone() {
                    Some(act) => n
                        .cursor(Cursor::Pointer)
                        .on_click(move |this: &mut SupApp, _, cx| this.run(act.clone(), cx)),
                    None => n,
                }
            }
            Prim::Button {
                x,
                y,
                w,
                h,
                label,
                act,
                look,
            } => {
                let act = act.clone();
                let look = *look;
                let n = row()
                    .absolute()
                    .left(*x)
                    .top(*y)
                    .w(*w)
                    .h(*h)
                    .items_center()
                    .justify_center()
                    .rounded(7)
                    .child(text(label).size(12).color(match look {
                        Look::Quiet => t.muted,
                        Look::Primary => Color::WHITE,
                        Look::Off => t.faint,
                        _ => t.text,
                    }));
                let n = match look {
                    Look::Hit => n.rounded(0).hover(move |n| n.bg(t.text_bright.alpha(0.03))),
                    Look::Quiet => n.hover(move |n| n.bg(t.surface_hover)),
                    Look::Outline => n
                        .border(1.0, t.border_strong)
                        .hover(move |n| n.bg(t.surface_hover)),
                    Look::Primary => {
                        let c = crate::theme::mix(t.blue, t.bg, 0.25);
                        n.bg(c).hover(move |n| n.bg(t.blue))
                    }
                    Look::Off => n.border(1.0, t.border),
                };
                if look == Look::Off {
                    n
                } else {
                    n.cursor(Cursor::Pointer)
                        .on_click(move |this: &mut SupApp, _, cx| this.run(act.clone(), cx))
                }
            }
            Prim::Reply { thread, x, y, w, h } => {
                let id = thread.clone();
                let value = app
                    .open()
                    .and_then(|v| app.threads.get(&format!("{}\n{thread}", v.pr.key())));
                let value = value.map_or("", |u| u.reply.as_str());
                stack()
                    .absolute()
                    .left(*x)
                    .top(*y)
                    .w(*w)
                    .h(*h)
                    .rounded(8)
                    .bg(t.bg)
                    .border(1.0, t.border_strong)
                    .child(
                        editor(value)
                            .key(format!("reply:{thread}"))
                            .size_full()
                            .px(10)
                            .py(7)
                            .size(13)
                            .line_height(18.0 / 13.0)
                            .color(t.text_bright)
                            .placeholder("Reply…")
                            .on_change(move |this: &mut SupApp, e, _| this.set_reply(&id, e.text)),
                    )
            }
        });
    }
    out
}

/// A scroller of `n` full-width rows of different heights, only the visible ones built.
pub fn rows(
    key: &str,
    n: usize,
    width: f32,
    height: impl Fn(&SupApp, usize) -> f32 + 'static,
    build: impl Fn(&SupApp, usize) -> Node + 'static,
) -> Node {
    masonry(n)
        .key(key)
        .column_width(width)
        .item_aspect(move |this: &SupApp, i| width / height(this, i).max(0.5))
        .item(build)
        .indicators()
}

/// The style of ordinary interface text.
pub fn ui(size: f32, color: Color) -> Style {
    Style::new(crate::fonts::ui(), size, color)
}
pub fn mono(size: f32, color: Color) -> Style {
    Style::new(crate::fonts::code(), size, color)
}
pub fn span(text: impl Into<String>, style: Style) -> Span {
    Span {
        text: text.into(),
        style,
        link: None,
    }
}
