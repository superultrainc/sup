//! Apple iOS/macOS G² continuous squircle (`kCACornerCurveContinuous`) GPU vector renderer.
//!
//! Uses the exact PaintCode / Apple `UIBezierPath(roundedRect:cornerRadius:)` 3-cubic Bézier
//! corner decomposition (`cornerSmoothing ≈ 0.6`, tangent start `p = 1.52866483 * r`) so every
//! floating glass card, selected row, and modal has true continuous curvature with zero circular kink.

use gpui::{
    AnyElement, Background, Bounds, Path, PathBuilder, Pixels, Point, Rgba, Styled, canvas, div,
    linear_color_stop, linear_gradient, point, prelude::*, px,
};

/// Tangent distance factor from corner vertex for Apple's continuous corner curve.
const P_FACTOR: f32 = 1.528_664_8;

// Exact Apple UIBezierPath continuous corner control points (in units of `u = p / P_FACTOR`),
// expressed as `(along_incoming_edge, along_outgoing_edge)` measured from the corner vertex.
const C1_A: (f32, f32) = (1.088_493_2, 0.0);
const C1_B: (f32, f32) = (0.868_406_9, 0.0);
const END_1: (f32, f32) = (0.631_494_0, 0.074_911_76);

const C2_A: (f32, f32) = (0.372_823_9, 0.169_060_13);
const C2_B: (f32, f32) = (0.169_060_13, 0.372_823_9);
const END_2: (f32, f32) = (0.074_911_76, 0.631_494_0);

const C3_A: (f32, f32) = (0.0, 0.868_406_9);
const C3_B: (f32, f32) = (0.0, 1.088_493_2);
const END_3: (f32, f32) = (0.0, P_FACTOR);

#[inline]
fn corner_pt(
    vx: f32,
    vy: f32,
    in_dx: f32,
    in_dy: f32,
    out_dx: f32,
    out_dy: f32,
    u: f32,
    (a, b): (f32, f32),
) -> Point<Pixels> {
    point(
        px(vx + in_dx * a * u + out_dx * b * u),
        px(vy + in_dy * a * u + out_dy * b * u),
    )
}

#[allow(clippy::too_many_arguments)]
fn add_continuous_corner(
    pb: &mut PathBuilder,
    vx: f32,
    vy: f32,
    in_dx: f32,
    in_dy: f32,
    out_dx: f32,
    out_dy: f32,
    u: f32,
) {
    let pt = |pair| corner_pt(vx, vy, in_dx, in_dy, out_dx, out_dy, u, pair);
    pb.cubic_bezier_to(pt(END_1), pt(C1_A), pt(C1_B));
    pb.cubic_bezier_to(pt(END_2), pt(C2_A), pt(C2_B));
    pb.cubic_bezier_to(pt(END_3), pt(C3_A), pt(C3_B));
}

fn effective_unit(w: f32, h: f32, radius: f32) -> (f32, f32) {
    let max_p = (w * 0.5).min(h * 0.5).max(0.0);
    let p = (radius.max(0.0) * P_FACTOR).min(max_p);
    let u = p / P_FACTOR;
    (p, u)
}

/// Builds a closed continuous squircle path (either filled or stroked) inside `bounds` inset by `inset`.
pub fn build_squircle_path(
    bounds: Bounds<Pixels>,
    radius: f32,
    inset: f32,
    stroke_width: Option<f32>,
) -> Option<Path> {
    let x0 = bounds.origin.x.as_f32() + inset;
    let y0 = bounds.origin.y.as_f32() + inset;
    let w = bounds.size.width.as_f32() - inset * 2.0;
    let h = bounds.size.height.as_f32() - inset * 2.0;
    if w <= 1.0 || h <= 1.0 {
        return None;
    }
    let x1 = x0 + w;
    let y1 = y0 + h;
    let r = (radius - inset).max(0.0);
    let (p, u) = effective_unit(w, h, r);

    let mut pb = match stroke_width {
        Some(sw) => PathBuilder::stroke(px(sw)),
        None => PathBuilder::fill(),
    };

    // Start on top edge after top-left continuous curve, moving clockwise
    pb.move_to(point(px(x0 + p), px(y0)));
    pb.line_to(point(px(x1 - p), px(y0)));
    if u > 0.05 {
        // Top-right corner: incoming (-1, 0), outgoing (0, +1)
        add_continuous_corner(&mut pb, x1, y0, -1.0, 0.0, 0.0, 1.0, u);
    }
    pb.line_to(point(px(x1), px(y1 - p)));
    if u > 0.05 {
        // Bottom-right corner: incoming (0, -1), outgoing (-1, 0)
        add_continuous_corner(&mut pb, x1, y1, 0.0, -1.0, -1.0, 0.0, u);
    }
    pb.line_to(point(px(x0 + p), px(y1)));
    if u > 0.05 {
        // Bottom-left corner: incoming (+1, 0), outgoing (0, -1)
        add_continuous_corner(&mut pb, x0, y1, 1.0, 0.0, 0.0, -1.0, u);
    }
    pb.line_to(point(px(x0), px(y0 + p)));
    if u > 0.05 {
        // Top-left corner: incoming (0, +1), outgoing (+1, 0)
        add_continuous_corner(&mut pb, x0, y0, 0.0, 1.0, 1.0, 0.0, u);
    }
    pb.close();
    pb.build().ok()
}

fn border_gradient(border: Rgba, top_highlight: Option<Rgba>) -> Option<Background> {
    match top_highlight {
        Some(top) if top.a > 0.001 || border.a > 0.001 => Some(linear_gradient(
            180.0,
            linear_color_stop(top, 0.0),
            linear_color_stop(border, 1.0),
        )),
        _ if border.a > 0.001 => Some(border.into()),
        _ => None,
    }
}

/// Renders ONLY the continuous squircle vector fill (behind children).
pub fn squircle_fill(radius: f32, fill: impl Into<Background>) -> AnyElement {
    let fill_bg: Background = fill.into();
    div()
        .absolute()
        .inset_0()
        .size_full()
        .child(
            canvas(
                move |_bounds, _window, _cx| {},
                move |bounds, _, window, _cx| {
                    if let Some(fill_path) = build_squircle_path(bounds, radius, 0.0, None) {
                        window.paint_path(fill_path, fill_bg);
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Renders ONLY the crisp 1px continuous squircle rim (smooth top-to-bottom gradient, zero notch),
/// intended to be painted cleanly over clipped scroll content so the glass edge stays razor-sharp.
pub fn squircle_border(radius: f32, border: Rgba, top_highlight: Option<Rgba>) -> AnyElement {
    let rim_bg = border_gradient(border, top_highlight);
    div()
        .absolute()
        .inset_0()
        .size_full()
        .child(
            canvas(
                move |_bounds, _window, _cx| {},
                move |bounds, _, window, _cx| {
                    if let Some(bg) = rim_bg
                        && let Some(stroke_path) =
                            build_squircle_path(bounds, radius, 0.5, Some(1.0))
                    {
                        window.paint_path(stroke_path, bg);
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Renders an absolute full-bleed Apple continuous squircle surface (GPU vector fill + single
/// razor-sharp 1px continuous gradient rim) behind a container's children.
pub fn squircle_surface(
    radius: f32,
    fill: impl Into<Background>,
    border: Rgba,
    top_highlight: Option<Rgba>,
) -> AnyElement {
    let fill_bg: Background = fill.into();
    let rim_bg = border_gradient(border, top_highlight);
    div()
        .absolute()
        .inset_0()
        .size_full()
        .child(
            canvas(
                move |_bounds, _window, _cx| {},
                move |bounds, _, window, _cx| {
                    if let Some(fill_path) = build_squircle_path(bounds, radius, 0.0, None) {
                        window.paint_path(fill_path, fill_bg);
                    }
                    if let Some(bg) = rim_bg
                        && let Some(stroke_path) =
                            build_squircle_path(bounds, radius, 0.5, Some(1.0))
                    {
                        window.paint_path(stroke_path, bg);
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    fn continuous_squircle_builds_fill_and_rim() {
        let b = Bounds::new(point(px(0.0), px(0.0)), size(px(400.0), px(200.0)));
        assert!(build_squircle_path(b, 20.0, 0.0, None).is_some());
        assert!(build_squircle_path(b, 20.0, 0.5, Some(1.0)).is_some());
        // Tight height (e.g. 36px row with 12px radius) compresses cleanly without failing
        let row = Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(36.0)));
        assert!(build_squircle_path(row, 12.0, 0.0, None).is_some());
        assert!(build_squircle_path(row, 12.0, 0.5, Some(1.0)).is_some());
    }
}
