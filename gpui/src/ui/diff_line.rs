//! One diff line, unified or split, drawn by a single element instead of a tree of divs, so a
//! row costs layout one node. The geometry is what the flex layout of that tree came to:
//! number cells right-aligned, the sign, then the code, wrapped or cut with an ellipsis.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use crate::theme::current_theme;

use gpui::{
    App, AvailableSpace, Bounds, ContentMask, Element, ElementId, GlobalElementId, HighlightStyle,
    InspectorElementId, LayoutId, Pixels, Rgba, SharedString, Style, TextAlign, TextRun, TextStyle,
    TruncateFrom, Window, WrappedLine, fill, point, px, relative, size,
};

/// Height of one line of code.
const LINE: f32 = 21.0;

/// One half of a split row, or the whole of a unified one.
pub struct Side {
    pub bg: Rgba,
    pub num_fg: Rgba,
    pub sign: &'static str,
    /// Line numbers: text (may be empty), cell start and width, right padding.
    pub numbers: [(SharedString, f32, f32, f32); 2],
    pub sign_x: f32,
    pub code_x: f32,
    pub pad_right: f32,
    pub text: SharedString,
    pub highlights: Vec<(Range<usize>, HighlightStyle)>,
}

/// A side with no line on it: only its background.
pub enum Half {
    Line(Side),
    Empty(Rgba),
}

pub struct DiffLineEl {
    halves: Rc<Vec<Half>>,
    /// The line between the halves of a split row.
    divider: Rgba,
    wrap: bool,
    code_family: SharedString,
}

impl DiffLineEl {
    pub fn new(halves: Vec<Half>, divider: Rgba, wrap: bool, code_family: SharedString) -> Self {
        Self {
            halves: Rc::new(halves),
            divider,
            wrap,
            code_family,
        }
    }
}

/// gpui snaps each element's edges to whole pixels this way.
fn snap(v: f32, scale: f32) -> f32 {
    let d = v * scale;
    (d.abs() - 0.5).ceil().max(0.0).copysign(d) / scale
}

/// Where half `i` of `n` starts and ends in a row `width` wide.
fn half_span(i: usize, n: usize, width: f32) -> (f32, f32) {
    if n == 1 {
        return (0.0, width);
    }
    let w = (width - 1.0) / 2.0;
    let x = i as f32 * (w + 1.0);
    (x, x + w)
}

fn styled(style: &TextStyle, family: &SharedString, size_px: f32) -> (TextStyle, Pixels) {
    let mut s = style.clone();
    s.font_family = family.clone();
    (s, px(size_px))
}

type Lines = smallvec::SmallVec<[WrappedLine; 1]>;

/// The row width the code was last wrapped for, and each half's lines at it.
#[derive(Default)]
pub struct Wrapped {
    row_w: f32,
    halves: smallvec::SmallVec<[Lines; 2]>,
}

/// The code text of a side, shaped as `StyledText` in a div of `width` would.
fn shape_code(
    side: &Side,
    width: f32,
    wrap: bool,
    style: &TextStyle,
    family: &SharedString,
    window: &mut Window,
    cx: &mut App,
) -> Lines {
    let (mut style, font_size) = styled(style, family, 13.0);
    style.color = current_theme().text.into();
    let mut runs: Vec<TextRun> = Vec::with_capacity(side.highlights.len() * 2 + 1);
    let mut at = 0;
    for (range, highlight) in &side.highlights {
        if at < range.start {
            runs.push(style.clone().to_run(range.start - at));
        }
        runs.push(style.clone().highlight(*highlight).to_run(range.len()));
        at = range.end;
    }
    if at < side.text.len() {
        runs.push(style.to_run(side.text.len() - at));
    }
    let mut text = side.text.clone();
    let width = px(width.max(0.0));
    if !wrap {
        let fits = window
            .text_system()
            .shape_text(text.clone(), font_size, &runs, None, None)
            .is_ok_and(|lines| lines.iter().all(|l| l.size(px(LINE)).width <= width));
        if !fits {
            let mut wrapper = cx.text_system().line_wrapper(style.font(), font_size);
            let (cut, cut_runs) =
                wrapper.truncate_line(text.clone(), width, "…", &runs, TruncateFrom::End);
            runs = cut_runs.into_owned();
            text = cut;
        }
    }
    window
        .text_system()
        .shape_text(text, font_size, &runs, wrap.then_some(width), None)
        .unwrap_or_default()
}

impl Element for DiffLineEl {
    type RequestLayoutState = (TextStyle, Rc<RefCell<Wrapped>>);
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let text_style = window.text_style();
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        let wrapped = Rc::new(RefCell::new(Wrapped::default()));
        let layout = if self.wrap {
            let (halves, family) = (self.halves.clone(), self.code_family.clone());
            let (text_style, wrapped) = (text_style.clone(), wrapped.clone());
            window.request_measured_layout(style, move |known, available, window, cx| {
                let Some(row_w) = known.width.or(match available.width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                }) else {
                    return size(px(0.0), px(LINE));
                };
                let mut wrapped = wrapped.borrow_mut();
                if wrapped.halves.is_empty() || wrapped.row_w != row_w.as_f32() {
                    wrapped.row_w = row_w.as_f32();
                    wrapped.halves = halves
                        .iter()
                        .enumerate()
                        .map(|(i, half)| {
                            let Half::Line(side) = half else {
                                return Lines::new();
                            };
                            let (x0, x1) = half_span(i, halves.len(), row_w.as_f32());
                            let code_w = x1 - x0 - side.code_x - side.pad_right;
                            shape_code(side, code_w, true, &text_style, &family, window, cx)
                        })
                        .collect();
                }
                let lines = wrapped
                    .halves
                    .iter()
                    .map(|h| {
                        h.iter()
                            .map(|l| l.wrap_boundaries().len() + 1)
                            .sum::<usize>()
                    })
                    .fold(1, usize::max);
                size(row_w, px(LINE * lines as f32))
            })
        } else {
            style.size.height = px(LINE).into();
            window.request_layout(style, [], cx)
        };
        (layout, (text_style, wrapped))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (text_style, wrapped): &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let scale = window.scale_factor();
        let (left, top) = (bounds.left().as_f32(), bounds.top());
        // The width the lines were wrapped to, before it was snapped.
        let wrapped = wrapped.borrow();
        let row_w = if self.wrap {
            wrapped.row_w
        } else {
            bounds.size.width.as_f32()
        };
        let halves = self.halves.clone();
        let n = halves.len();
        let at = |x: f32| px(snap(left + x, scale));
        for (i, half) in halves.iter().enumerate() {
            let (x0, x1) = half_span(i, n, row_w);
            let area = Bounds::from_corners(point(at(x0), top), point(at(x1), bounds.bottom()));
            let side = match half {
                Half::Empty(bg) => {
                    window.paint_quad(fill(area, *bg));
                    None
                }
                Half::Line(side) => {
                    window.paint_quad(fill(area, side.bg));
                    Some(side)
                }
            };
            if let Some(side) = side {
                let small = |text: SharedString, size_px: f32, window: &mut Window| {
                    let (mut s, font_size) = styled(text_style, &self.code_family, size_px);
                    s.color = side.num_fg.into();
                    let run = s.to_run(text.len());
                    window
                        .text_system()
                        .shape_line(text, font_size, &[run], None)
                };
                for (number, cell_x, cell_w, pad) in &side.numbers {
                    if number.is_empty() {
                        continue;
                    }
                    let line = small(number.clone(), 11.0, window);
                    // Whole points, as gpui's text element measures, not device pixels.
                    let w = line.width().as_f32().ceil();
                    let x = at(x0 + cell_x + cell_w - pad - w);
                    let _ = line.paint(point(x, top), px(19.0), TextAlign::Left, None, window, cx);
                }
                let sign = small(SharedString::new_static(side.sign), 12.0, window);
                let x = at(x0 + side.sign_x);
                let _ = sign.paint(point(x, top), px(19.0), TextAlign::Left, None, window, cx);

                let code_w = x1 - x0 - side.code_x - side.pad_right;
                let shaped;
                let lines: &[WrappedLine] = match wrapped.halves.get(i) {
                    Some(lines) => lines,
                    None => {
                        shaped = shape_code(
                            side,
                            code_w,
                            false,
                            text_style,
                            &self.code_family,
                            window,
                            cx,
                        );
                        &shaped
                    }
                };
                let origin = point(at(x0 + side.code_x), top);
                let code = Bounds::from_corners(
                    origin,
                    point(at(x0 + side.code_x + code_w), top + px(LINE)),
                );
                let paint_code = |window: &mut Window, cx: &mut App| {
                    let mut y = top;
                    for line in lines {
                        let origin = point(code.left(), y);
                        let area = Some(code);
                        let _ = line.paint_background(
                            origin,
                            px(LINE),
                            TextAlign::Left,
                            area,
                            window,
                            cx,
                        );
                        let _ = line.paint(origin, px(LINE), TextAlign::Left, area, window, cx);
                        y += line.size(px(LINE)).height;
                    }
                };
                if self.wrap {
                    paint_code(window, cx);
                } else {
                    window.with_content_mask(Some(ContentMask { bounds: code }), |window| {
                        paint_code(window, cx)
                    });
                }
            }
            if i == 0 && n == 2 {
                let (_, x1) = half_span(0, n, row_w);
                window.paint_quad(fill(
                    Bounds::from_corners(point(at(x1), top), point(at(x1 + 1.0), bounds.bottom())),
                    self.divider,
                ));
            }
        }
    }
}
