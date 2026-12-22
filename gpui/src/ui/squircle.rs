//! Apple iOS/macOS G² continuous squircle (`kCACornerCurveContinuous`) GPU vector renderer.
//!
//! Uses the exact PaintCode / Apple `UIBezierPath(roundedRect:cornerRadius:)` 3-cubic Bézier
//! corner decomposition (`cornerSmoothing ≈ 0.6`, tangent start `p = 1.52866483 * r`) so every
//! floating glass card, selected row, and modal has true continuous curvature with zero circular kink.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use gpui::{
    AnyElement, Background, Bounds, Path, PathBuilder, Pixels, Point, Rgba, Styled, canvas, div,
    linear_color_stop, linear_gradient, point, prelude::*, px,
};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
struct SquirclePathKey {
    x0_q: i32,
    y0_q: i32,
    w_q: i32,
    h_q: i32,
    r_q: i32,
    inset_q: i32,
    stroke_q: i32, // -1 for fill, >= 0 for stroke width * 16
}

struct SquircleCache {
    map: HashMap<SquirclePathKey, Path>,
    order: VecDeque<SquirclePathKey>,
}

thread_local! {
    static SQUIRCLE_PATH_CACHE: RefCell<SquircleCache> = RefCell::new(SquircleCache {
        map: HashMap::with_capacity(256),
        order: VecDeque::with_capacity(256),
    });
}

#[inline]
fn quant4(v: f32) -> i32 {
    (v * 4.0).round() as i32
}

#[inline]
fn quant16(v: f32) -> i32 {
    (v * 16.0).round() as i32
}

/// Tangent distance factor from corner vertex for Apple's continuous corner curve.
const P_FACTOR: f32 = 1.528_664_8;

// Exact Apple UIBezierPath continuous corner control points (in units of `u = p / P_FACTOR`),
// expressed as `(along_incoming_edge, along_outgoing_edge)` measured from the corner vertex.
const C1_A: (f32, f32) = (1.088_493_2, 0.0);
const C1_B: (f32, f32) = (0.868_406_9, 0.0);
const END_1: (f32, f32) = (0.631_494, 0.074_911_76);

const C2_A: (f32, f32) = (0.372_823_9, 0.169_060_13);
const C2_B: (f32, f32) = (0.169_060_13, 0.372_823_9);
const END_2: (f32, f32) = (0.074_911_76, 0.631_494);

const C3_A: (f32, f32) = (0.0, 0.868_406_9);
const C3_B: (f32, f32) = (0.0, 1.088_493_2);
const END_3: (f32, f32) = (0.0, P_FACTOR);

#[inline]
fn cubic_1d(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let mt = 1.0 - t;
    mt * mt * mt * p0 + 3.0 * mt * mt * t * p1 + 3.0 * mt * t * t * p2 + t * t * t * p3
}

#[inline]
fn corner_xy(
    vx: f32,
    vy: f32,
    in_dx: f32,
    in_dy: f32,
    out_dx: f32,
    out_dy: f32,
    u: f32,
    (a, b): (f32, f32),
) -> (f32, f32) {
    (
        vx + in_dx * a * u + out_dx * b * u,
        vy + in_dy * a * u + out_dy * b * u,
    )
}

#[inline]
fn corner_pt(
    vx: f32,
    vy: f32,
    in_dx: f32,
    in_dy: f32,
    out_dx: f32,
    out_dy: f32,
    u: f32,
    pair: (f32, f32),
) -> Point<Pixels> {
    let (x, y) = corner_xy(vx, vy, in_dx, in_dy, out_dx, out_dy, u, pair);
    point(px(x), px(y))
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

#[allow(clippy::too_many_arguments)]
fn sample_continuous_corner(
    out: &mut Vec<(f32, f32)>,
    vx: f32,
    vy: f32,
    in_dx: f32,
    in_dy: f32,
    out_dx: f32,
    out_dy: f32,
    u: f32,
) {
    let xy = |pair| corner_xy(vx, vy, in_dx, in_dy, out_dx, out_dy, u, pair);
    let segs = [
        (xy((P_FACTOR, 0.0)), xy(C1_A), xy(C1_B), xy(END_1)),
        (xy(END_1), xy(C2_A), xy(C2_B), xy(END_2)),
        (xy(END_2), xy(C3_A), xy(C3_B), xy(END_3)),
    ];
    const STEPS: usize = 6;
    for (p0, p1, p2, p3) in segs {
        for s in 1..=STEPS {
            let t = s as f32 / STEPS as f32;
            out.push((
                cubic_1d(p0.0, p1.0, p2.0, p3.0, t),
                cubic_1d(p0.1, p1.1, p2.1, p3.1, t),
            ));
        }
    }
}

fn effective_unit(w: f32, h: f32, radius: f32) -> (f32, f32) {
    let max_p = (w * 0.5).min(h * 0.5).max(0.0);
    let p = (radius.max(0.0) * P_FACTOR).min(max_p);
    let u = p / P_FACTOR;
    (p, u)
}

/// Exact vertical inward offset `dy >= 0` of Apple's continuous squircle corner at horizontal
/// distance `dx >= 0` from the nearest vertical edge (in units of `u`).
fn continuous_corner_dy(dx: f32, u: f32) -> f32 {
    if u <= 0.01 {
        return 0.0;
    }
    let nx = dx / u;
    if nx >= P_FACTOR {
        return 0.0;
    }
    if nx <= 0.0 {
        return P_FACTOR * u;
    }
    // 3 monotonic cubic segments from (0, P_FACTOR) to (P_FACTOR, 0)
    let (x0, x1, x2, x3, y0, y1, y2, y3) = if nx <= END_2.0 {
        (0.0, 0.0, 0.0, END_2.0, P_FACTOR, C3_B.1, C3_A.1, END_2.1)
    } else if nx <= END_1.0 {
        (
            END_2.0, C2_B.0, C2_A.0, END_1.0, END_2.1, C2_B.1, C2_A.1, END_1.1,
        )
    } else {
        (END_1.0, C1_B.0, C1_A.0, P_FACTOR, END_1.1, 0.0, 0.0, 0.0)
    };
    let mut lo = 0.0_f32;
    let mut hi = 1.0_f32;
    for _ in 0..12 {
        let mid = 0.5 * (lo + hi);
        if cubic_1d(x0, x1, x2, x3, mid) < nx {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    cubic_1d(y0, y1, y2, y3, 0.5 * (lo + hi)) * u
}

/// Returns `(y_top, y_bottom)` of the interior of an outer continuous squircle at horizontal coordinate `x`.
pub fn outer_squircle_y_bounds(
    outer: Bounds<Pixels>,
    outer_radius: f32,
    inset: f32,
    x: f32,
) -> (f32, f32) {
    let ox0 = outer.origin.x.as_f32() + inset;
    let oy0 = outer.origin.y.as_f32() + inset;
    let ow = (outer.size.width.as_f32() - inset * 2.0).max(0.0);
    let oh = (outer.size.height.as_f32() - inset * 2.0).max(0.0);
    let ox1 = ox0 + ow;
    let oy1 = oy0 + oh;
    let r = (outer_radius - inset).max(0.0);
    let (_p, u) = effective_unit(ow, oh, r);
    let dx = (x - ox0).min(ox1 - x).max(0.0);
    let dy = continuous_corner_dy(dx, u);
    (oy0 + dy, oy1 - dy)
}

/// Builds (or fetches from the thread-local tessellation cache) a closed continuous squircle path
/// (either filled or stroked) inside `bounds` inset by `inset`.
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

    let key = SquirclePathKey {
        x0_q: quant4(x0),
        y0_q: quant4(y0),
        w_q: quant4(w),
        h_q: quant4(h),
        r_q: quant16(radius),
        inset_q: quant16(inset),
        stroke_q: stroke_width.map(quant16).unwrap_or(-1),
    };

    if let Some(hit) = SQUIRCLE_PATH_CACHE.with(|c| c.borrow().map.get(&key).cloned()) {
        return Some(hit);
    }

    let x1 = x0 + w;
    let y1 = y0 + h;
    let r = (radius - inset).max(0.0);
    let (p, u) = effective_unit(w, h, r);

    let mut pb = match stroke_width {
        Some(sw) => PathBuilder::stroke(px(sw)),
        None => PathBuilder::fill(),
    };

    pb.move_to(point(px(x0 + p), px(y0)));
    pb.line_to(point(px(x1 - p), px(y0)));
    if u > 0.05 {
        add_continuous_corner(&mut pb, x1, y0, -1.0, 0.0, 0.0, 1.0, u);
    }
    pb.line_to(point(px(x1), px(y1 - p)));
    if u > 0.05 {
        add_continuous_corner(&mut pb, x1, y1, 0.0, -1.0, -1.0, 0.0, u);
    }
    pb.line_to(point(px(x0 + p), px(y1)));
    if u > 0.05 {
        add_continuous_corner(&mut pb, x0, y1, 1.0, 0.0, 0.0, -1.0, u);
    }
    pb.line_to(point(px(x0), px(y0 + p)));
    if u > 0.05 {
        add_continuous_corner(&mut pb, x0, y0, 0.0, 1.0, 1.0, 0.0, u);
    }
    pb.close();
    let built = pb.build().ok()?;
    SQUIRCLE_PATH_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        if !cache.map.contains_key(&key) {
            while cache.map.len() >= 256 {
                let Some(oldest) = cache.order.pop_front() else {
                    break;
                };
                cache.map.remove(&oldest);
            }
            cache.order.push_back(key);
        }
        cache.map.insert(key, built.clone());
    });
    Some(built)
}

/// Samples a closed clockwise polyline around `bounds`'s continuous squircle, subdividing
/// horizontally across the outer squircle's left/right corner zones for sub-pixel curve clipping.
fn sample_squircle_loop(
    bounds: Bounds<Pixels>,
    radius: f32,
    inset: f32,
    outer_corner_left: f32,
    outer_corner_right: f32,
) -> Vec<(f32, f32)> {
    let x0 = bounds.origin.x.as_f32() + inset;
    let y0 = bounds.origin.y.as_f32() + inset;
    let w = bounds.size.width.as_f32() - inset * 2.0;
    let h = bounds.size.height.as_f32() - inset * 2.0;
    if w <= 1.0 || h <= 1.0 {
        return Vec::new();
    }
    let x1 = x0 + w;
    let y1 = y0 + h;
    let r = (radius - inset).max(0.0);
    let (p, u) = effective_unit(w, h, r);

    let mut pts = Vec::with_capacity(140);
    let top_start_x = x0 + p;
    let top_end_x = x1 - p;

    // Top edge left -> right (dense inside outer corner zones)
    pts.push((top_start_x, y0));
    if top_start_x < outer_corner_left {
        let end = outer_corner_left.min(top_end_x);
        let mut x = top_start_x + 1.5;
        while x < end {
            pts.push((x, y0));
            x += 1.5;
        }
        pts.push((end, y0));
    }
    if top_end_x > outer_corner_right {
        let start = outer_corner_right.max(top_start_x);
        pts.push((start, y0));
        let mut x = start + 1.5;
        while x < top_end_x {
            pts.push((x, y0));
            x += 1.5;
        }
    }
    pts.push((top_end_x, y0));

    // Top-right corner
    if u > 0.05 {
        sample_continuous_corner(&mut pts, x1, y0, -1.0, 0.0, 0.0, 1.0, u);
    }
    // Right edge
    pts.push((x1, y1 - p));
    // Bottom-right corner
    if u > 0.05 {
        sample_continuous_corner(&mut pts, x1, y1, 0.0, -1.0, -1.0, 0.0, u);
    }
    // Bottom edge right -> left (dense inside outer corner zones)
    if top_end_x > outer_corner_right {
        let start = outer_corner_right.max(top_start_x);
        let mut x = top_end_x - 1.5;
        while x > start {
            pts.push((x, y1));
            x -= 1.5;
        }
        pts.push((start, y1));
    }
    if top_start_x < outer_corner_left {
        let end = outer_corner_left.min(top_end_x);
        pts.push((end, y1));
        let mut x = end - 1.5;
        while x > top_start_x {
            pts.push((x, y1));
            x -= 1.5;
        }
    }
    pts.push((top_start_x, y1));
    // Bottom-left corner
    if u > 0.05 {
        sample_continuous_corner(&mut pts, x0, y1, 1.0, 0.0, 0.0, -1.0, u);
    }
    // Left edge
    pts.push((x0, y0 + p));
    // Top-left corner
    if u > 0.05 {
        sample_continuous_corner(&mut pts, x0, y0, 0.0, 1.0, 1.0, 0.0, u);
    }
    pts
}

/// Builds `(fill_path, stroke_path)` for an inner continuous squircle clipped strictly inside an
/// outer continuous squircle (e.g. a `12px` selected row scrolling past a `20px` card's rounded corners).
pub fn build_clipped_squircle_paths(
    bounds: Bounds<Pixels>,
    radius: f32,
    outer: Bounds<Pixels>,
    outer_radius: f32,
) -> (Option<Path>, Option<Path>) {
    let outer_inset = 0.5;
    let ow = (outer.size.width.as_f32() - outer_inset * 2.0).max(0.0);
    let oh = (outer.size.height.as_f32() - outer_inset * 2.0).max(0.0);
    let (outer_p, _) = effective_unit(ow, oh, (outer_radius - outer_inset).max(0.0));
    let ox0 = outer.origin.x.as_f32() + outer_inset;
    let ox1 = ox0 + ow;

    // Fast path: completely inside the flat vertical band of the outer squircle
    let oy0 = outer.origin.y.as_f32() + outer_inset;
    let oy1 = oy0 + oh;
    let by0 = bounds.origin.y.as_f32();
    let by1 = by0 + bounds.size.height.as_f32();
    if by0 >= oy0 + outer_p && by1 <= oy1 - outer_p {
        return (
            build_squircle_path(bounds, radius, 0.0, None),
            build_squircle_path(bounds, radius, 0.5, Some(1.0)),
        );
    }

    // Completely outside outer vertical bounds
    if by1 <= oy0 || by0 >= oy1 {
        return (None, None);
    }

    let corner_left = ox0 + outer_p;
    let corner_right = ox1 - outer_p;

    // 1. Clipped fill polygon
    let fill_pts = sample_squircle_loop(bounds, radius, 0.0, corner_left, corner_right);
    let fill_path = if fill_pts.len() >= 3 {
        let mut pb = PathBuilder::fill();
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for (i, &(x, y)) in fill_pts.iter().enumerate() {
            let (yt, yb) = outer_squircle_y_bounds(outer, outer_radius, outer_inset, x);
            let cy = y.clamp(yt, yb);
            min_y = min_y.min(cy);
            max_y = max_y.max(cy);
            let pt = point(px(x), px(cy));
            if i == 0 {
                pb.move_to(pt);
            } else {
                pb.line_to(pt);
            }
        }
        if max_y - min_y > 0.5 {
            pb.close();
            pb.build().ok()
        } else {
            None
        }
    } else {
        None
    };

    // 2. Clipped stroke path — emit ONLY segments inside the outer squircle (no false cut line!)
    let stroke_pts = sample_squircle_loop(bounds, radius, 0.5, corner_left, corner_right);
    let stroke_path = if stroke_pts.len() >= 3 {
        let is_inside = |(x, y): (f32, f32)| -> bool {
            let (yt, yb) = outer_squircle_y_bounds(outer, outer_radius, outer_inset, x);
            y >= yt - 0.1 && y <= yb + 0.1
        };
        let crossing = |a: (f32, f32), b: (f32, f32), a_in: bool| -> (f32, f32) {
            let mut lo = 0.0_f32;
            let mut hi = 1.0_f32;
            for _ in 0..10 {
                let mid = 0.5 * (lo + hi);
                let p = (a.0 + (b.0 - a.0) * mid, a.1 + (b.1 - a.1) * mid);
                if is_inside(p) == a_in {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let t = 0.5 * (lo + hi);
            (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
        };

        let mut pb = PathBuilder::stroke(px(1.0));
        let mut any = false;
        let mut pen_down = false;
        let n = stroke_pts.len();
        for i in 0..n {
            let a = stroke_pts[i];
            let b = stroke_pts[(i + 1) % n];
            let a_in = is_inside(a);
            let b_in = is_inside(b);
            match (a_in, b_in) {
                (true, true) => {
                    if !pen_down {
                        pb.move_to(point(px(a.0), px(a.1)));
                        pen_down = true;
                    }
                    pb.line_to(point(px(b.0), px(b.1)));
                    any = true;
                }
                (true, false) => {
                    let c = crossing(a, b, true);
                    if !pen_down {
                        pb.move_to(point(px(a.0), px(a.1)));
                    }
                    pb.line_to(point(px(c.0), px(c.1)));
                    pen_down = false;
                    any = true;
                }
                (false, true) => {
                    let c = crossing(a, b, false);
                    pb.move_to(point(px(c.0), px(c.1)));
                    pb.line_to(point(px(b.0), px(b.1)));
                    pen_down = true;
                    any = true;
                }
                (false, false) => {
                    pen_down = false;
                }
            }
        }
        if any { pb.build().ok() } else { None }
    } else {
        None
    };

    (fill_path, stroke_path)
}

/// Paints a double-hairline glass bevel:
/// 1. `1pt` dark outer groove (`inset = 0.5pt`) framing all 4 edges & continuous corners.
/// 2. `1pt` symmetric top + bottom specular bright inner rim (`inset = 1.5pt`), bright on top
///    and bottom edges & continuous corner arcs, half-intensity on vertical left/right sides.
fn paint_symmetric_rim(
    bounds: Bounds<Pixels>,
    radius: f32,
    outer_groove: Option<Rgba>,
    border: Rgba,
    top_highlight: Option<Rgba>,
    window: &mut gpui::Window,
) {
    let h = bounds.size.height.as_f32().max(1.0);
    let has_groove = outer_groove.is_some_and(|g| g.a > 0.001);
    if let Some(groove) = outer_groove
        && groove.a > 0.001
        && let Some(groove_path) = build_squircle_path(bounds, radius, 0.5, Some(1.0))
    {
        window.paint_path(groove_path, groove);
    }

    let inner_inset = if has_groove { 1.5 } else { 0.5 };
    let inner_h = (h - inner_inset * 2.0).max(1.0);
    // Corner specular transition wraps cleanly around the full continuous corner arc (radius * 2.1)
    let corner_stop = ((radius * 2.1) / inner_h).clamp(0.04, 0.38);

    // Pass 1: uniform vertical side rim + top specular edge & upper continuous corners
    let primary_bg: Option<Background> = match top_highlight {
        Some(top) if top.a > 0.001 || border.a > 0.001 => Some(linear_gradient(
            180.0,
            linear_color_stop(top, 0.0),
            linear_color_stop(border, corner_stop),
        )),
        _ if border.a > 0.001 => Some(border.into()),
        _ => None,
    };
    let need_bottom = top_highlight.is_some_and(|top| top.a > border.a + 0.005);
    let inner_path = if primary_bg.is_some() || need_bottom {
        build_squircle_path(bounds, radius, inner_inset, Some(1.0))
    } else {
        None
    };

    if let Some(bg) = primary_bg
        && let Some(ref stroke_path) = inner_path
    {
        window.paint_path(stroke_path.clone(), bg);
    }

    // Pass 2: matching symmetric bottom specular rim (~94% of top boost, Porter-Duff inverse-over)
    if let Some(top) = top_highlight
        && top.a > border.a + 0.005
        && let Some(stroke_path) = inner_path
    {
        let target_bottom = (border.a + (top.a - border.a) * 0.94).min(1.0);
        let boost_a = ((target_bottom - border.a) / (1.0 - border.a).max(0.001)).clamp(0.0, 1.0);
        let boost = Rgba { a: boost_a, ..top };
        let clear = Rgba { a: 0.0, ..top };
        let bottom_bg = linear_gradient(
            0.0,
            linear_color_stop(boost, 0.0),
            linear_color_stop(clear, corner_stop),
        );
        window.paint_path(stroke_path, bottom_bg);
    }
}

/// Paints a curve-hugging concentric continuous-squircle optical bevel glow symmetrically on top,
/// bottom, and all four continuous corners (wrapping perpendicular to the corner curve, with a
/// whisper of glass thickness along the vertical sides — matching macOS Liquid Glass refraction).
fn paint_edge_sheen(bounds: Bounds<Pixels>, radius: f32, sheen: Rgba, window: &mut gpui::Window) {
    if sheen.a <= 0.001 {
        return;
    }
    let inner_h = (bounds.size.height.as_f32() - 4.0).max(1.0);
    let corner_stop = ((radius * 2.1) / inner_h).clamp(0.04, 0.38);

    // Concentric inset continuous-squircle rings (center inset, stroke width, weight)
    // forming a smooth exponential inner bevel that hugs all four rounded corners cleanly.
    const RINGS: [(f32, f32, f32); 5] = [
        (2.5, 1.4, 0.56),
        (3.8, 1.6, 0.34),
        (5.2, 1.8, 0.20),
        (6.8, 2.0, 0.11),
        (8.5, 2.0, 0.055),
    ];

    for (ring_inset, stroke_w, weight) in RINGS {
        let Some(ring_path) = build_squircle_path(bounds, radius, ring_inset, Some(stroke_w))
        else {
            continue;
        };
        let top_a = (sheen.a * weight).clamp(0.0, 1.0);
        let side_a = (top_a * 0.09).clamp(0.0, 1.0);
        let top_c = Rgba { a: top_a, ..sheen };
        let side_c = Rgba { a: side_a, ..sheen };
        let boost_a = ((top_a * 0.94 - side_a) / (1.0 - side_a).max(0.001)).clamp(0.0, 1.0);
        let bot_c = Rgba {
            a: boost_a,
            ..sheen
        };
        let clear = Rgba { a: 0.0, ..sheen };

        let top_grad = linear_gradient(
            180.0,
            linear_color_stop(top_c, 0.0),
            linear_color_stop(side_c, corner_stop),
        );
        if boost_a > 0.001 {
            // Pass 1: top edge + top continuous corners + whisper vertical thickness
            window.paint_path(ring_path.clone(), top_grad);
            // Pass 2: symmetric bottom edge + bottom continuous corners
            window.paint_path(
                ring_path,
                linear_gradient(
                    0.0,
                    linear_color_stop(bot_c, 0.0),
                    linear_color_stop(clear, corner_stop),
                ),
            );
        } else {
            window.paint_path(ring_path, top_grad);
        }
    }
}

/// Anchors a genuine macOS 26+ `NSGlassEffectView` pane directly behind this GPUI card,
/// synchronizing its clipped screen bounds, corner radius, and opacity at 120Hz.
pub fn native_pane_glass(
    slot: usize,
    active_count: usize,
    radius: f32,
    opacity: f32,
) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .size_full()
        .child(
            canvas(
                move |_bounds, _window, _cx| {},
                move |bounds, _, window, _cx| {
                    let visible = bounds.intersect(&window.content_mask().bounds);
                    crate::macos_app::update_native_pane_glass(
                        window,
                        slot,
                        active_count,
                        visible,
                        radius,
                        opacity,
                    );
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Renders ONLY the continuous squircle vector fill (behind children), optionally layered with
/// a symmetric top + bottom internal optical glass sheen clipped to the exact squircle.
pub fn squircle_fill(
    radius: f32,
    fill: impl Into<Background>,
    edge_sheen: Option<Rgba>,
) -> AnyElement {
    let fill_bg: Background = fill.into();
    let fill_inset = if edge_sheen.is_some() { 1.0 } else { 0.0 };
    div()
        .absolute()
        .inset_0()
        .size_full()
        .child(
            canvas(
                move |_bounds, _window, _cx| {},
                move |bounds, _, window, _cx| {
                    if let Some(fill_path) = build_squircle_path(bounds, radius, fill_inset, None) {
                        window.paint_path(fill_path, fill_bg);
                    }
                    if let Some(sheen) = edge_sheen {
                        paint_edge_sheen(bounds, radius, sheen, window);
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Renders a double-hairline continuous squircle rim (`1pt` dark outer groove + `1pt` symmetric
/// top/bottom specular inner rim), painted cleanly over clipped scroll content.
pub fn squircle_border(
    radius: f32,
    outer_groove: Option<Rgba>,
    border: Rgba,
    top_highlight: Option<Rgba>,
) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .size_full()
        .child(
            canvas(
                move |_bounds, _window, _cx| {},
                move |bounds, _, window, _cx| {
                    paint_symmetric_rim(
                        bounds,
                        radius,
                        outer_groove,
                        border,
                        top_highlight,
                        window,
                    );
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Recessed capsule bevel overlay (dark top lip → lit bottom lip) painted over both the track
/// and 1pt-inset fill so the groove rims the fill.
pub fn inset_capsule_bevel(top: Rgba, bottom: Rgba, stroke_w: f32) -> AnyElement {
    let grad: Background = linear_gradient(
        180.0,
        linear_color_stop(top, 0.0),
        linear_color_stop(bottom, 1.0),
    );
    div()
        .absolute()
        .inset_0()
        .size_full()
        .child(
            canvas(
                move |_bounds, _window, _cx| {},
                move |bounds, _, window, _cx| {
                    let r = (bounds.size.height.as_f32() * 0.5).max(1.0);
                    let inset = stroke_w * 0.5;
                    if let Some(stroke_path) = build_squircle_path(bounds, r, inset, Some(stroke_w))
                    {
                        window.paint_path(stroke_path, grad);
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Renders an absolute full-bleed Apple continuous squircle surface (GPU vector fill + single
/// razor-sharp 1px symmetric specular rim) behind a container's children.
pub fn squircle_surface(
    radius: f32,
    fill: impl Into<Background>,
    border: Rgba,
    top_highlight: Option<Rgba>,
) -> AnyElement {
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
                    paint_symmetric_rim(bounds, radius, None, border, top_highlight, window);
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Continuous-squircle hover overlay bound to a parent `.group(group_name)` so hovering a
/// squircle button matches its exact corner curve instead of showing a circular pill behind it.
pub fn squircle_hover_fill(
    group: impl Into<gpui::SharedString>,
    radius: f32,
    fill: impl Into<Background>,
) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .size_full()
        .opacity(0.0)
        .group_hover(group.into(), |s| s.opacity(1.0))
        .child(squircle_surface(
            radius,
            fill,
            crate::theme::TRANSPARENT,
            None,
        ))
        .into_any_element()
}

/// Like [`squircle_surface`], but clips both fill and stroke strictly inside the enclosing
/// container's continuous squircle (`window.content_mask().bounds` with `outer_radius`) so
/// scrolling rows NEVER poke out past the outer card's rounded corners!
pub fn squircle_surface_clipped(
    radius: f32,
    outer_radius: f32,
    fill: impl Into<Background>,
    border: Rgba,
    top_highlight: Option<Rgba>,
) -> AnyElement {
    let fill_bg: Background = fill.into();
    let rim_bg: Option<Background> = match top_highlight {
        Some(top) if top.a > 0.001 || border.a > 0.001 => Some(linear_gradient(
            180.0,
            linear_color_stop(top, 0.0),
            linear_color_stop(border, 1.0),
        )),
        _ if border.a > 0.001 => Some(border.into()),
        _ => None,
    };
    div()
        .absolute()
        .inset_0()
        .size_full()
        .child(
            canvas(
                move |_bounds, _window, _cx| {},
                move |bounds, _, window, _cx| {
                    let outer = window.content_mask().bounds;
                    let (fill_path, stroke_path) =
                        build_clipped_squircle_paths(bounds, radius, outer, outer_radius);
                    if let Some(fp) = fill_path {
                        window.paint_path(fp, fill_bg);
                    }
                    if let Some(bg) = rim_bg
                        && let Some(sp) = stroke_path
                    {
                        window.paint_path(sp, bg);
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
        let row = Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(36.0)));
        assert!(build_squircle_path(row, 12.0, 0.0, None).is_some());
        assert!(build_squircle_path(row, 12.0, 0.5, Some(1.0)).is_some());
    }

    #[test]
    fn outer_squircle_corner_curve_is_monotonic_and_clamps_scrolled_row() {
        let outer = Bounds::new(point(px(0.0), px(0.0)), size(px(1000.0), px(500.0)));
        let (y_edge, _) = outer_squircle_y_bounds(outer, 20.0, 0.5, 0.5);
        let (y_8, _) = outer_squircle_y_bounds(outer, 20.0, 0.5, 8.0);
        let (y_24, _) = outer_squircle_y_bounds(outer, 20.0, 0.5, 24.0);
        let (y_mid, _) = outer_squircle_y_bounds(outer, 20.0, 0.5, 500.0);
        assert!(y_edge > y_8 && y_8 > y_24 && y_24 >= y_mid);
        assert!((y_mid - 0.5).abs() < 0.01);
        assert!(y_8 > 3.0 && y_8 < 7.0, "expected ~4.5px at x=8, got {y_8}");
        assert!(y_24 < 1.0, "expected <1px at x=24, got {y_24}");

        // Partially scrolled selected row overlapping top corner builds clipped fill + stroke
        let scrolled_row = Bounds::new(point(px(8.0), px(-10.0)), size(px(984.0), px(36.0)));
        let (fp, sp) = build_clipped_squircle_paths(scrolled_row, 12.0, outer, 20.0);
        assert!(fp.is_some());
        assert!(sp.is_some());
    }
}
