//! Celebratory 120Hz GPU vector animations for starring `superultrainc/sup`.
//!
//! Renders an Apple/Linear-grade tactile star celebration using pure GPUI `canvas` + `PathBuilder`:
//! - Rounded-tip 5-point hero star with anticipation squash, elastic overshoot pop, alternating
//!   360° spin, champagne-white peak flash, and landing specular glint.
//! - Layered golden halo aura, dual concentric shockwave rings, and cel-shaded sunburst rays.
//! - Multi-shape particle fountain / radial burst (mini 5-point stars, twinkling 4-point sparkles,
//!   3D-fluttering confetti ribbons, and glowing ember dots) with exponential air drag + gravity.
//! - Supports up to [`MAX_ACTIVE_BURSTS`] overlapping live bursts for rapid-fire spam clicks.
//! - Zero idle overhead: once all bursts expire (`> CELEBRATION_DURATION_SECS`), no frames are
//!   requested and idle CPU returns immediately to `0.0%`.

use std::f32::consts::{PI, TAU};
use std::time::Instant;

use gpui::{
    AnyElement, Bounds, Path, PathBuilder, Pixels, Rgba, Styled, canvas, div, linear_color_stop,
    linear_gradient, point, prelude::*, px,
};

use super::squircle::build_squircle_path;

/// Total lifetime of an inline star celebration burst (e.g., Feedback modal button).
pub const CELEBRATION_DURATION_SECS: f32 = 1.35;

/// Total lifetime of the centered global overlay (burst + readable hold + smooth fade-out).
pub const GLOBAL_OVERLAY_DURATION_SECS: f32 = 2.60;

/// Maximum simultaneous overlapping bursts when clicking rapidly.
pub const MAX_ACTIVE_BURSTS: usize = 4;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum StarBurstOrigin {
    FeedbackModal,
    Global,
}

impl StarBurstOrigin {
    #[inline]
    pub const fn duration_secs(self) -> f32 {
        match self {
            Self::FeedbackModal => CELEBRATION_DURATION_SECS,
            Self::Global => GLOBAL_OVERLAY_DURATION_SECS,
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct StarBurst {
    pub started_at: Instant,
    pub seq: u64,
    pub combo: u32,
    pub origin: StarBurstOrigin,
}

#[derive(Copy, Clone, Debug)]
pub struct ActiveBurstSample {
    pub elapsed: f32,
    pub seq: u64,
    pub combo: u32,
}

#[derive(Copy, Clone, Debug)]
pub struct StarPose {
    pub scale_x: f32,
    pub scale_y: f32,
    pub rotation: f32,
    pub dy: f32,
    /// 0..1 white-gold hot flash intensity at peak pop.
    pub flash: f32,
    /// 0..1 landing specular glint bloom intensity on the upper-right star tip.
    pub glint: f32,
    /// 0..1 soft warm golden glow halo intensity behind the star.
    pub aura: f32,
}

impl Default for StarPose {
    fn default() -> Self {
        Self {
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            dy: 0.0,
            flash: 0.0,
            glint: 0.0,
            aura: 0.0,
        }
    }
}

#[inline]
fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

#[inline]
fn smoothstep(t: f32) -> f32 {
    let t = clamp01(t);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - clamp01(t);
    1.0 - u * u * u
}

#[inline]
fn ease_out_quint(t: f32) -> f32 {
    let u = 1.0 - clamp01(t);
    1.0 - u * u * u * u * u
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn rgba_hex(hex: u32, a: f32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a: clamp01(a),
    }
}

#[inline]
fn mix_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = clamp01(t);
    Rgba {
        r: lerp(a.r, b.r, t),
        g: lerp(a.g, b.g, t),
        b: lerp(a.b, b.b, t),
        a: lerp(a.a, b.a, t),
    }
}

#[inline]
fn with_alpha(c: Rgba, a: f32) -> Rgba {
    Rgba {
        a: clamp01(a),
        ..c
    }
}

/// Fast deterministic SplitMix64 hash -> `[0.0, 1.0)` for seeded burst randomness.
#[inline]
fn hash_f32(seed: u64, idx: u64, salt: u64) -> f32 {
    let mut x = seed
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ idx.wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ salt.wrapping_mul(0x94D0_49BB_1331_11EB);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    ((x >> 40) as f32) / ((1u64 << 24) as f32)
}

/// Evaluates the hero star's elastic pose at `t` seconds after click.
pub fn evaluate_star_pose(t: f32, seq: u64, combo: u32) -> StarPose {
    if t < 0.0 || t >= CELEBRATION_DURATION_SECS {
        return StarPose::default();
    }

    let dir = if seq.is_multiple_of(2) { 1.0 } else { -1.0 };
    let combo_boost = ((combo.saturating_sub(1)).min(4) as f32) * 0.06;

    // 1. Squash & stretch + elastic spring settle
    let (scale_x, scale_y) = if t < 0.075 {
        // Anticipation squash
        let s = smoothstep(t / 0.075);
        (1.0 + 0.16 * s, 1.0 - 0.28 * s)
    } else if t < 0.215 {
        // Explosive launch overshoot
        let u = (t - 0.075) / 0.140;
        let e = ease_out_cubic(u);
        let peak = 1.64 + combo_boost;
        let sx = lerp(1.16, peak * 0.96, e);
        let sy = lerp(0.72, peak * 1.04, e);
        (sx, sy)
    } else if t < 0.90 {
        // Underdamped spring settle back to 1.0
        let dt = t - 0.215;
        let peak_amp = 0.64 + combo_boost;
        let osc = peak_amp * (-6.4 * dt).exp() * (17.5 * dt).cos();
        let stretch_diff = 0.08 * (-9.0 * dt).exp() * (17.5 * dt).cos();
        let sx = (1.0 + osc - stretch_diff).max(0.55);
        let sy = (1.0 + osc + stretch_diff).max(0.55);
        (sx, sy)
    } else {
        (1.0, 1.0)
    };

    // 2. Wind-up tilt -> full 360° spin -> celebratory micro-wiggle
    let rotation = if t < 0.075 {
        -0.26 * dir * smoothstep(t / 0.075)
    } else if t < 0.62 {
        let u = (t - 0.075) / 0.545;
        let spin = lerp(-0.26, TAU, ease_out_quint(u));
        let wiggle = 0.14 * (-7.5 * u).exp() * (TAU * 1.8 * u).sin();
        (spin + wiggle) * dir
    } else if t < 0.88 {
        let u = (t - 0.62) / 0.26;
        let residual = 0.05 * (1.0 - u) * (PI * 2.0 * u).sin();
        residual * dir
    } else {
        0.0
    };

    // 3. Playful upward hop arc
    let dy = if t < 0.075 {
        1.4 * smoothstep(t / 0.075)
    } else if t < 0.46 {
        let u = (t - 0.075) / 0.385;
        let hop_height = 6.5 + combo_boost * 24.0;
        let arc = (u * PI).sin();
        -hop_height * arc * (1.0 - 0.22 * u)
    } else if t < 0.62 {
        // Subtle landing micro-bounce
        let u = (t - 0.46) / 0.16;
        -1.5 * (u * PI).sin()
    } else {
        0.0
    };

    // 4. White-gold peak flash
    let flash = if (0.06..0.38).contains(&t) {
        let u = (t - 0.06) / 0.32;
        (1.0 - u).powf(1.8) * 0.88
    } else {
        0.0
    };

    // 5. Specular landing glint on upper-right tip
    let glint = if (0.44..0.98).contains(&t) {
        let u = (t - 0.44) / 0.54;
        (u * PI).sin().powf(1.4)
    } else {
        0.0
    };

    // 6. Soft warm aura behind star
    let aura = if (0.05..0.75).contains(&t) {
        let u = (t - 0.05) / 0.70;
        let rise = clamp01(u / 0.14);
        let fade = (1.0 - u).powf(1.6);
        rise * fade
    } else {
        0.0
    };

    StarPose {
        scale_x,
        scale_y,
        rotation,
        dy,
        flash,
        glint,
        aura,
    }
}

/// Builds a smooth rounded-tip 5-point star centered at `(cx, cy)`.
pub fn build_rounded_star_path(
    cx: f32,
    cy: f32,
    outer_r: f32,
    inner_ratio: f32,
    scale_x: f32,
    scale_y: f32,
    rotation: f32,
    stroke_width: Option<f32>,
) -> Option<Path> {
    if outer_r <= 0.3 {
        return None;
    }
    let inner_r = outer_r * inner_ratio;
    let cos_r = rotation.cos();
    let sin_r = rotation.sin();

    let mut verts = [(0.0_f32, 0.0_f32); 10];
    for (i, v) in verts.iter_mut().enumerate() {
        let a = -PI * 0.5 + (i as f32) * (PI / 5.0);
        let rad = if i % 2 == 0 { outer_r } else { inner_r };
        // Apply squash/stretch in local star space, then rotate
        let lx = a.cos() * rad * scale_x;
        let ly = a.sin() * rad * scale_y;
        let rx = lx * cos_r - ly * sin_r;
        let ry = lx * sin_r + ly * cos_r;
        *v = (cx + rx, cy + ry);
    }

    let mut pb = match stroke_width {
        Some(sw) => PathBuilder::stroke(px(sw)),
        None => PathBuilder::fill(),
    };

    for i in 0..10 {
        let prev = verts[(i + 9) % 10];
        let curr = verts[i];
        let next = verts[(i + 1) % 10];
        // Plumper rounding on outer tips, crisp gentle fillet in inner valleys
        let k = if i % 2 == 0 { 0.23 } else { 0.16 };
        let p_in = (lerp(curr.0, prev.0, k), lerp(curr.1, prev.1, k));
        let p_out = (lerp(curr.0, next.0, k), lerp(curr.1, next.1, k));
        let c1 = (lerp(p_in.0, curr.0, 0.66), lerp(p_in.1, curr.1, 0.66));
        let c2 = (lerp(p_out.0, curr.0, 0.66), lerp(p_out.1, curr.1, 0.66));

        if i == 0 {
            pb.move_to(point(px(p_in.0), px(p_in.1)));
        } else {
            pb.line_to(point(px(p_in.0), px(p_in.1)));
        }
        pb.cubic_bezier_to(
            point(px(p_out.0), px(p_out.1)),
            point(px(c1.0), px(c1.1)),
            point(px(c2.0), px(c2.1)),
        );
    }
    pb.close();
    pb.build().ok()
}

/// Builds a sleek concave 4-point astro sparkle (`✦`).
fn build_four_point_sparkle_path(cx: f32, cy: f32, r: f32, rotation: f32) -> Option<Path> {
    if r <= 0.35 {
        return None;
    }
    let cos_r = rotation.cos();
    let sin_r = rotation.sin();
    let xform = |lx: f32, ly: f32| {
        point(
            px(cx + lx * cos_r - ly * sin_r),
            px(cy + lx * sin_r + ly * cos_r),
        )
    };

    let c = r * 0.22;
    let mut pb = PathBuilder::fill();
    pb.move_to(xform(0.0, -r));
    pb.cubic_bezier_to(xform(r, 0.0), xform(c, -c), xform(c, -c));
    pb.cubic_bezier_to(xform(0.0, r), xform(c, c), xform(c, c));
    pb.cubic_bezier_to(xform(-r, 0.0), xform(-c, c), xform(-c, c));
    pb.cubic_bezier_to(xform(0.0, -r), xform(-c, -c), xform(-c, -c));
    pb.close();
    pb.build().ok()
}

/// Builds a smooth ellipse path (fill) centered at `(cx, cy)` with radii `(rx, ry)`.
fn build_ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Option<Path> {
    if rx <= 0.25 || ry <= 0.25 {
        return None;
    }
    const K: f32 = 0.552_284_8;
    let krx = rx * K;
    let kry = ry * K;
    let mut pb = PathBuilder::fill();
    pb.move_to(point(px(cx), px(cy - ry)));
    pb.cubic_bezier_to(
        point(px(cx + rx), px(cy)),
        point(px(cx + krx), px(cy - ry)),
        point(px(cx + rx), px(cy - kry)),
    );
    pb.cubic_bezier_to(
        point(px(cx), px(cy + ry)),
        point(px(cx + rx), px(cy + kry)),
        point(px(cx + krx), px(cy + ry)),
    );
    pb.cubic_bezier_to(
        point(px(cx - rx), px(cy)),
        point(px(cx - krx), px(cy + ry)),
        point(px(cx - rx), px(cy + kry)),
    );
    pb.cubic_bezier_to(
        point(px(cx), px(cy - ry)),
        point(px(cx - rx), px(cy - kry)),
        point(px(cx - krx), px(cy - ry)),
    );
    pb.close();
    pb.build().ok()
}

/// Builds a smooth circle path (fill or stroke) via 4 cubic Bézier quadrants.
fn build_circle_path(cx: f32, cy: f32, r: f32, stroke_width: Option<f32>) -> Option<Path> {
    if r <= 0.25 {
        return None;
    }
    const K: f32 = 0.552_284_8;
    let kr = r * K;
    let mut pb = match stroke_width {
        Some(sw) => PathBuilder::stroke(px(sw)),
        None => PathBuilder::fill(),
    };
    pb.move_to(point(px(cx), px(cy - r)));
    pb.cubic_bezier_to(
        point(px(cx + r), px(cy)),
        point(px(cx + kr), px(cy - r)),
        point(px(cx + r), px(cy - kr)),
    );
    pb.cubic_bezier_to(
        point(px(cx), px(cy + r)),
        point(px(cx + r), px(cy + kr)),
        point(px(cx + kr), px(cy + r)),
    );
    pb.cubic_bezier_to(
        point(px(cx - r), px(cy)),
        point(px(cx - kr), px(cy + r)),
        point(px(cx - r), px(cy + kr)),
    );
    pb.cubic_bezier_to(
        point(px(cx), px(cy - r)),
        point(px(cx - r), px(cy - kr)),
        point(px(cx - kr), px(cy - r)),
    );
    pb.close();
    pb.build().ok()
}

/// Builds a fluttering confetti ribbon / rounded capsule centered at `(cx, cy)`.
fn build_ribbon_path(
    cx: f32,
    cy: f32,
    half_w: f32,
    half_h: f32,
    rotation: f32,
) -> Option<Path> {
    if half_w <= 0.3 || half_h <= 0.2 {
        return None;
    }
    let cos_r = rotation.cos();
    let sin_r = rotation.sin();
    let xform = |lx: f32, ly: f32| {
        point(
            px(cx + lx * cos_r - ly * sin_r),
            px(cy + lx * sin_r + ly * cos_r),
        )
    };
    let mut pb = PathBuilder::fill();
    pb.move_to(xform(-half_w, -half_h));
    pb.line_to(xform(half_w, -half_h));
    pb.line_to(xform(half_w, half_h));
    pb.line_to(xform(-half_w, half_h));
    pb.close();
    pb.build().ok()
}

fn celebration_palette(is_light: bool) -> [Rgba; 7] {
    if is_light {
        [
            rgba_hex(0xEAB308, 1.0), // rich gold
            rgba_hex(0xD97706, 1.0), // warm amber
            rgba_hex(0xF59E0B, 1.0), // bright marigold
            rgba_hex(0xE11D48, 1.0), // rose coral
            rgba_hex(0x059669, 1.0), // mint emerald
            rgba_hex(0x0284C7, 1.0), // sky blue
            rgba_hex(0x9333EA, 1.0), // vibrant violet
        ]
    } else {
        [
            rgba_hex(0xFFD166, 1.0), // radiant gold
            rgba_hex(0xF59E0B, 1.0), // warm amber
            rgba_hex(0xFFF3C4, 1.0), // champagne white
            rgba_hex(0xFB7185, 1.0), // coral pink
            rgba_hex(0x34D399, 1.0), // mint emerald
            rgba_hex(0x38BDF8, 1.0), // sky cyan
            rgba_hex(0xC084FC, 1.0), // soft lavender
        ]
    }
}

fn paint_burst_fx(
    cx: f32,
    cy: f32,
    burst: ActiveBurstSample,
    is_light: bool,
    scale_mult: f32,
    window: &mut gpui::Window,
) {
    let t = burst.elapsed;
    if t < 0.0 || t >= CELEBRATION_DURATION_SECS {
        return;
    }

    let gold = if is_light {
        rgba_hex(0xEAB308, 1.0)
    } else {
        rgba_hex(0xFFD166, 1.0)
    };
    let champagne = if is_light {
        rgba_hex(0xFDE047, 1.0)
    } else {
        rgba_hex(0xFFF6D6, 1.0)
    };
    let palette = celebration_palette(is_light);
    let combo_extra = (burst.combo.saturating_sub(1)).min(4);

    // 1. Expanding golden shockwave ring
    if (0.05..0.48).contains(&t) {
        let u = (t - 0.05) / 0.43;
        let r = lerp(3.5, 31.0 * scale_mult, ease_out_cubic(u));
        let sw = lerp(2.3, 0.25, u);
        let alpha = (1.0 - u).powf(1.5) * if is_light { 0.72 } else { 0.85 };
        if let Some(p) = build_circle_path(cx, cy, r, Some(sw)) {
            window.paint_path(p, with_alpha(gold, alpha));
        }
    }

    // 2. Secondary inner champagne sparkle ring
    if (0.10..0.52).contains(&t) {
        let u = (t - 0.10) / 0.42;
        let r = lerp(2.5, 22.0 * scale_mult, ease_out_cubic(u));
        let sw = lerp(1.5, 0.2, u);
        let alpha = (1.0 - u).powf(1.6) * if is_light { 0.55 } else { 0.68 };
        if let Some(p) = build_circle_path(cx, cy, r, Some(sw)) {
            window.paint_path(p, with_alpha(champagne, alpha));
        }
    }

    // 3. Cel-shaded sunburst speed rays
    if (0.06..0.38).contains(&t) {
        let u = (t - 0.06) / 0.32;
        let r_out = lerp(7.0, 32.0 * scale_mult, ease_out_quint(u));
        let r_in = lerp(4.0, 31.5 * scale_mult, smoothstep(u));
        if r_out - r_in > 0.6 {
            let ray_count = 8 + (combo_extra.min(2) as usize) * 2;
            let ray_alpha = (1.0 - u).powf(1.3) * 0.88;
            let ray_sw = lerp(1.8, 0.5, u);
            let jitter_base = hash_f32(burst.seq, 777, 1) * 0.25;
            for i in 0..ray_count {
                let frac = i as f32 / ray_count as f32;
                let angle = frac * TAU + jitter_base;
                let (ca, sa) = (angle.cos(), angle.sin());
                let mut pb = PathBuilder::stroke(px(ray_sw));
                pb.move_to(point(px(cx + ca * r_in), px(cy + sa * r_in)));
                pb.line_to(point(px(cx + ca * r_out), px(cy + sa * r_out)));
                if let Ok(path) = pb.build() {
                    let col = if i % 2 == 0 { gold } else { champagne };
                    window.paint_path(path, with_alpha(col, ray_alpha));
                }
            }
        }
    }

    // 4. Multi-shape particle fountain / radial confetti & twinkling sparkles
    let particle_count = 20 + (combo_extra as usize) * 3;
    for i in 0..particle_count {
        let idx = i as u64;
        let delay = 0.045 + hash_f32(burst.seq, idx, 10) * 0.055;
        let life = 0.68 + hash_f32(burst.seq, idx, 11) * 0.54;
        let pt = t - delay;
        if pt <= 0.0 || pt >= life {
            continue;
        }
        let u = pt / life;

        // Deterministic launch angle & speed
        let r_ang = hash_f32(burst.seq, idx, 12);
        let r_spd = hash_f32(burst.seq, idx, 13);
        let angle = (i as f32 / particle_count as f32) * TAU + (r_ang - 0.5) * 0.38;
        let speed = lerp(105.0, 235.0, r_spd) * scale_mult * (1.0 + combo_extra as f32 * 0.06);
        let drag = 3.15_f32;
        let gravity = 125.0_f32;
        let upward_bias = -34.0_f32;

        // Closed-form exponential drag displacement + gentle gravity
        let vx = angle.cos() * speed;
        let vy = angle.sin() * speed + upward_bias;
        let drag_factor = (1.0 - (-drag * pt).exp()) / drag;
        let px_x = cx + vx * drag_factor;
        let px_y = cy + vy * drag_factor + 0.5 * gravity * pt * pt;

        // Snappy pop-in, smooth fade-out in final 38%
        let pop_in = clamp01(pt / 0.045);
        let fade_out = if u > 0.62 {
            1.0 - smoothstep((u - 0.62) / 0.38)
        } else {
            1.0
        };
        let alpha = pop_in * fade_out;
        if alpha <= 0.01 {
            continue;
        }

        // Color & shape assignment (gold-heavy with celebratory accents)
        let color_pick = hash_f32(burst.seq, idx, 14);
        let color = if color_pick < 0.42 {
            palette[0] // gold
        } else if color_pick < 0.60 {
            palette[1] // amber
        } else if color_pick < 0.72 {
            palette[2] // champagne
        } else {
            let accent_i = 3 + ((idx as usize + burst.seq as usize) % 4);
            palette[accent_i]
        };

        let size_seed = hash_f32(burst.seq, idx, 15);
        let spin_dir = if (idx + burst.seq).is_multiple_of(2) {
            1.0
        } else {
            -1.0
        };
        let spin_speed = lerp(3.5, 11.0, hash_f32(burst.seq, idx, 16)) * spin_dir;
        let phase = hash_f32(burst.seq, idx, 17) * TAU;
        let shrink = lerp(1.0, 0.45, smoothstep((u - 0.55).max(0.0) / 0.45));

        match i % 4 {
            0 => {
                // Shooting-star stardust comet tail behind the spinning mini-star
                if pt > 0.03 && u < 0.72 {
                    let prev_t = (pt - 0.042).max(0.0);
                    let prev_drag = (1.0 - (-drag * prev_t).exp()) / drag;
                    let tx = cx + vx * prev_drag;
                    let ty = cy + vy * prev_drag + 0.5 * gravity * prev_t * prev_t;
                    let mut pb = PathBuilder::stroke(px(1.35 * scale_mult * shrink));
                    pb.move_to(point(px(tx), px(ty)));
                    pb.line_to(point(px(px_x), px(px_y)));
                    if let Ok(trail) = pb.build() {
                        window.paint_path(trail, with_alpha(champagne, alpha * 0.44));
                    }
                }
                // Mini 5-point spinning star
                let r = lerp(2.8, 5.0, size_seed) * scale_mult * pop_in * shrink;
                if let Some(p) = build_rounded_star_path(
                    px_x,
                    px_y,
                    r,
                    0.44,
                    1.0,
                    1.0,
                    phase + spin_speed * pt,
                    None,
                ) {
                    window.paint_path(p, with_alpha(color, alpha * 0.96));
                }
            }
            1 => {
                // Twinkling 4-point astro sparkle
                let twinkle = 0.52 + 0.48 * (pt * 22.0 + phase).sin();
                let r = lerp(2.8, 5.4, size_seed) * scale_mult * pop_in * shrink * (0.7 + 0.3 * twinkle);
                if let Some(p) = build_four_point_sparkle_path(
                    px_x,
                    px_y,
                    r,
                    phase * 0.5 + spin_speed * 0.35 * pt,
                ) {
                    window.paint_path(p, with_alpha(color, alpha * (0.65 + 0.35 * twinkle)));
                }
            }
            2 => {
                // 3D-fluttering confetti ribbon
                let flutter = (pt * 14.0 + phase).cos().abs().max(0.28);
                let hw = lerp(2.4, 3.8, size_seed) * scale_mult * pop_in * shrink;
                let hh = lerp(1.1, 1.8, size_seed) * scale_mult * flutter * pop_in * shrink;
                if let Some(p) = build_ribbon_path(px_x, px_y, hw, hh, phase + spin_speed * pt) {
                    window.paint_path(p, with_alpha(color, alpha * 0.92));
                }
            }
            _ => {
                // Glowing ember spark dot
                let r = lerp(1.3, 2.5, size_seed) * scale_mult * pop_in * shrink;
                if let Some(p) = build_circle_path(px_x, px_y, r, None) {
                    window.paint_path(p, with_alpha(color, alpha * 0.9));
                }
            }
        }
    }

    // 5. Combo >= 3 mid-air secondary firework pop!
    if burst.combo >= 3 && (0.24..0.95).contains(&t) {
        let st = t - 0.24;
        let su = st / 0.71;
        let fx_x = cx + (hash_f32(burst.seq, 900, 1) - 0.5) * 44.0 * scale_mult;
        let fx_y = cy - lerp(28.0, 46.0, hash_f32(burst.seq, 900, 2)) * scale_mult;

        if st < 0.26 {
            let ru = st / 0.26;
            let rr = lerp(2.0, 17.0 * scale_mult, ease_out_cubic(ru));
            if let Some(ring) = build_circle_path(fx_x, fx_y, rr, Some(lerp(1.5, 0.2, ru))) {
                window.paint_path(ring, with_alpha(champagne, (1.0 - ru).powf(1.5) * 0.78));
            }
        }

        let sparks = 10_usize;
        let fade = if su > 0.55 {
            1.0 - smoothstep((su - 0.55) / 0.45)
        } else {
            clamp01(st / 0.04)
        };
        if fade > 0.01 {
            let drag_s = (1.0 - (-3.6 * st).exp()) / 3.6;
            for j in 0..sparks {
                let a = (j as f32 / sparks as f32) * TAU + hash_f32(burst.seq, 901, j as u64) * 0.28;
                let spd = lerp(65.0, 125.0, hash_f32(burst.seq, 902, j as u64)) * scale_mult;
                let sx = fx_x + a.cos() * spd * drag_s;
                let sy = fx_y + a.sin() * spd * drag_s + 0.5 * 95.0 * st * st;
                let col = palette[(j + burst.seq as usize) % palette.len()];
                let sr = lerp(1.5, 3.2, hash_f32(burst.seq, 903, j as u64)) * scale_mult * (1.0 - 0.4 * su);
                if j % 2 == 0 {
                    if let Some(p) = build_four_point_sparkle_path(sx, sy, sr * 1.2, st * 4.0) {
                        window.paint_path(p, with_alpha(col, fade * 0.92));
                    }
                } else if let Some(p) = build_circle_path(sx, sy, sr * 0.65, None) {
                    window.paint_path(p, with_alpha(col, fade * 0.88));
                }
            }
        }
    }
}

fn paint_hero_star(
    cx: f32,
    cy: f32,
    base_size: f32,
    filled: bool,
    idle_color: Rgba,
    is_light: bool,
    pose: StarPose,
    window: &mut gpui::Window,
) {
    let star_cy = cy + pose.dy;
    let outer_r = base_size * 0.52;

    // Soft warm golden glow behind star during celebration
    if pose.aura > 0.005 {
        let glow_col = if is_light {
            rgba_hex(0xF59E0B, 1.0)
        } else {
            rgba_hex(0xFFD166, 1.0)
        };
        for &(mult, alpha_scale) in &[(1.75_f32, 0.14_f32), (1.28, 0.22), (0.92, 0.30)] {
            if let Some(p) = build_circle_path(cx, star_cy, outer_r * mult * pose.scale_x.max(1.0), None) {
                window.paint_path(p, with_alpha(glow_col, pose.aura * alpha_scale));
            }
        }
    }

    if filled {
        let (top_gold, bot_gold, rim_gold) = if is_light {
            (
                rgba_hex(0xF7C948, 1.0),
                rgba_hex(0xD97706, 1.0),
                rgba_hex(0xB45309, 0.42),
            )
        } else {
            (
                rgba_hex(0xFFE584, 1.0),
                rgba_hex(0xF59E0B, 1.0),
                rgba_hex(0xB45309, 0.36),
            )
        };
        let flash_col = rgba_hex(0xFFFDF0, 1.0);
        let fill_top = mix_rgba(top_gold, flash_col, pose.flash);
        let fill_bot = mix_rgba(bot_gold, flash_col, pose.flash * 0.72);

        if let Some(fill_path) = build_rounded_star_path(
            cx,
            star_cy,
            outer_r,
            0.44,
            pose.scale_x,
            pose.scale_y,
            pose.rotation,
            None,
        ) {
            let grad = linear_gradient(
                180.0,
                linear_color_stop(fill_top, 0.0),
                linear_color_stop(fill_bot, 1.0),
            );
            window.paint_path(fill_path, grad);
        }
        if let Some(rim_path) = build_rounded_star_path(
            cx,
            star_cy,
            outer_r,
            0.44,
            pose.scale_x,
            pose.scale_y,
            pose.rotation,
            Some(0.65),
        ) {
            window.paint_path(rim_path, rim_gold);
        }
    } else if let Some(stroke_path) = build_rounded_star_path(
        cx,
        star_cy,
        outer_r * 0.94,
        0.44,
        pose.scale_x,
        pose.scale_y,
        pose.rotation,
        Some(1.3),
    ) {
        window.paint_path(stroke_path, idle_color);
    }

    // Specular 4-point landing glint right on the upper-right star tip
    if pose.glint > 0.01 {
        let gx = cx + outer_r * 0.62;
        let gy = star_cy - outer_r * 0.56;
        let gr = outer_r * 0.68 * pose.glint;
        let glint_col = if is_light {
            rgba_hex(0xFFFFFF, pose.glint * 0.95)
        } else {
            rgba_hex(0xFFFBE6, pose.glint * 0.96)
        };
        if let Some(p) = build_four_point_sparkle_path(gx, gy, gr, pose.glint * 0.65) {
            window.paint_path(p, glint_col);
        }
    }
}

/// Collects currently active bursts matching `origin` at `now`.
pub fn active_samples(
    bursts: &[StarBurst],
    origin: StarBurstOrigin,
    now: Instant,
) -> Vec<ActiveBurstSample> {
    if crate::theme::is_screenshot_mode() || bursts.is_empty() {
        return Vec::new();
    }
    let max_dur = origin.duration_secs();
    bursts
        .iter()
        .filter(|b| b.origin == origin)
        .filter_map(|b| {
            let elapsed = now.saturating_duration_since(b.started_at).as_secs_f32();
            (elapsed < max_dur).then_some(ActiveBurstSample {
                elapsed,
                seq: b.seq,
                combo: b.combo,
            })
        })
        .collect()
}

/// Renders the animated star icon + overflowing celebratory particle burst.
///
/// The element occupies exactly `size_px × size_px` in layout (zero layout shift), while its
/// GPU canvas freely paints shockwaves, sunburst rays, and particles bursting outward.
pub fn animated_star_icon(
    size_px: f32,
    starred: bool,
    idle_color: Rgba,
    is_light: bool,
    samples: Vec<ActiveBurstSample>,
    origin: StarBurstOrigin,
) -> AnyElement {
    let _ = origin;

    div()
        .relative()
        .size(px(size_px))
        .flex_none()
        .child(
            canvas(
                move |_bounds, _window, _cx| {},
                move |bounds: Bounds<Pixels>, _, window, _cx| {
                    let cx = bounds.origin.x.as_f32() + bounds.size.width.as_f32() * 0.5;
                    let cy = bounds.origin.y.as_f32() + bounds.size.height.as_f32() * 0.5;

                    let pose = samples
                        .last()
                        .map(|b| evaluate_star_pose(b.elapsed, b.seq, b.combo))
                        .unwrap_or_default();

                    let filled = starred || !samples.is_empty();

                    // Paint shockwaves, rays, and particles for every overlapping burst
                    for &b in &samples {
                        paint_burst_fx(cx, cy, b, is_light, 1.0, window);
                    }

                    // Paint hero star on top of inner rings so it stays crystal-clear
                    paint_hero_star(cx, cy, size_px, filled, idle_color, is_light, pose, window);
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Warm golden pill glow + diagonal specular sheen sweep inside the star button during burst.
pub fn star_pill_shimmer(
    radius: f32,
    is_light: bool,
    samples: &[ActiveBurstSample],
) -> Option<AnyElement> {
    let latest = samples.last().copied()?;
    let t = latest.elapsed;
    if !(0.0..0.95).contains(&t) {
        return None;
    }

    let glow_alpha = if t < 0.14 {
        smoothstep(t / 0.14)
    } else {
        (1.0 - (t - 0.14) / 0.81).powf(1.8)
    };
    let sheen_t = if (0.06..0.54).contains(&t) {
        Some((t - 0.06) / 0.48)
    } else {
        None
    };

    Some(
        div()
            .absolute()
            .inset_0()
            .size_full()
            .child(
                canvas(
                    move |_bounds, _window, _cx| {},
                    move |bounds: Bounds<Pixels>, _, window, _cx| {
                        let gold = if is_light {
                            rgba_hex(0xEAB308, 1.0)
                        } else {
                            rgba_hex(0xFFD166, 1.0)
                        };
                        // Warm golden squircle fill + crisp glowing border
                        if let Some(fill) = build_squircle_path(bounds, radius, 0.0, None) {
                            let bg_a = glow_alpha * if is_light { 0.18 } else { 0.22 };
                            window.paint_path(fill, with_alpha(gold, bg_a));
                        }
                        if let Some(rim) = build_squircle_path(bounds, radius, 0.5, Some(1.0)) {
                            let rim_a = glow_alpha * if is_light { 0.52 } else { 0.62 };
                            window.paint_path(rim, with_alpha(gold, rim_a));
                        }

                        // Diagonal champagne specular sheen gliding left -> right across the pill
                        if let Some(u) = sheen_t {
                            let x0 = bounds.origin.x.as_f32();
                            let y0 = bounds.origin.y.as_f32();
                            let w = bounds.size.width.as_f32();
                            let h = bounds.size.height.as_f32();
                            let sweep_x = lerp(x0 - 10.0, x0 + w + 10.0, ease_out_cubic(u));
                            let band_w = 14.0_f32;
                            let slant = h * 0.42;
                            let sheen_a = (u * PI).sin() * if is_light { 0.42 } else { 0.34 };

                            // Clamp ribbon horizontally inside the pill bounds
                            let lx0 = (sweep_x - band_w * 0.5).clamp(x0 + 2.0, x0 + w - 2.0);
                            let lx1 = (sweep_x + band_w * 0.5).clamp(x0 + 2.0, x0 + w - 2.0);
                            let bx0 = (sweep_x - band_w * 0.5 - slant).clamp(x0 + 2.0, x0 + w - 2.0);
                            let bx1 = (sweep_x + band_w * 0.5 - slant).clamp(x0 + 2.0, x0 + w - 2.0);

                            if lx1 - lx0 > 0.5 || bx1 - bx0 > 0.5 {
                                let mut pb = PathBuilder::fill();
                                pb.move_to(point(px(lx0), px(y0 + 1.0)));
                                pb.line_to(point(px(lx1), px(y0 + 1.0)));
                                pb.line_to(point(px(bx1), px(y0 + h - 1.0)));
                                pb.line_to(point(px(bx0), px(y0 + h - 1.0)));
                                pb.close();
                                if let Ok(path) = pb.build() {
                                    window.paint_path(path, rgba_hex(0xFFFDF0, sheen_a));
                                }
                            }
                        }
                    },
                )
                .size_full(),
            )
            .into_any_element(),
    )
}

/// Borderless centered star celebration overlay with soft radial scrim + `"Starred"` / GitHub logo + `"superultrainc/sup"`.
pub fn global_star_burst_overlay(
    is_light: bool,
    win_h: f32,
    samples: Vec<ActiveBurstSample>,
) -> Option<AnyElement> {
    let latest = samples.last().copied()?;
    let t = latest.elapsed;
    if !(0.0..GLOBAL_OVERLAY_DURATION_SECS).contains(&t) {
        return None;
    }

    // Smooth ease-out cubic entrance and exit
    let fade_in = ease_out_cubic(t / 0.22);
    let fade_out = if t > 2.15 {
        1.0 - ease_out_cubic((t - 2.15) / (GLOBAL_OVERLAY_DURATION_SECS - 2.15))
    } else {
        1.0
    };
    let hud_alpha = (fade_in * fade_out).clamp(0.0, 1.0);
    let text_in = ease_out_cubic((t - 0.05) / 0.22);
    let text_alpha = (text_in * fade_out).clamp(0.0, 1.0);
    let lift_y = lerp(6.0, 0.0, text_in) - lerp(0.0, 4.0, 1.0 - fade_out);
    let anchor_y = (win_h * 0.27).clamp(150.0, 235.0);

    let title_color = if is_light {
        rgba_hex(0xB45309, text_alpha)
    } else {
        rgba_hex(0xFFE07A, text_alpha)
    };
    let repo_color = if is_light {
        rgba_hex(0x1F2937, text_alpha * 0.86)
    } else {
        rgba_hex(0xEEF2EF, text_alpha * 0.90)
    };

    Some(
        div()
            .absolute()
            .inset_0()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .child(
                // Soft feathered radial scrim + radial fireworks + hero star canvas
                div()
                    .absolute()
                    .inset_0()
                    .size_full()
                    .child(
                        canvas(
                            move |_bounds, _window, _cx| {},
                            move |bounds: Bounds<Pixels>, _, window, _cx| {
                                let cx = bounds.origin.x.as_f32()
                                    + bounds.size.width.as_f32() * 0.5;
                                let ay = bounds.origin.y.as_f32() + anchor_y;
                                let star_cy = ay - 16.0 + lift_y * 0.35;

                                // Feathered borderless radial scrim (10 soft concentric ellipses)
                                if hud_alpha > 0.01 {
                                    let scrim_base = if is_light {
                                        rgba_hex(0xF6F4EE, 1.0)
                                    } else {
                                        rgba_hex(0x0A0E0C, 1.0)
                                    };
                                    let layers = 10_usize;
                                    for i in 0..layers {
                                        let frac = (layers - i) as f32 / layers as f32;
                                        let rx = lerp(56.0, 166.0, frac);
                                        let ry = lerp(36.0, 98.0, frac);
                                        let step_a = if is_light { 0.11 } else { 0.145 }
                                            * (1.0 - frac * 0.45)
                                            * hud_alpha;
                                        if let Some(p) =
                                            build_ellipse_path(cx, ay + 8.0, rx, ry)
                                        {
                                            window.paint_path(p, with_alpha(scrim_base, step_a));
                                        }
                                    }
                                }

                                // Radial shockwaves, sunburst rays, and multi-shape fireworks
                                for &b in &samples {
                                    paint_burst_fx(cx, star_cy, b, is_light, 1.38, window);
                                }

                                // Hero golden star: pops in cleanly, settles, holds, then fades out
                                let pose = evaluate_star_pose(latest.elapsed, latest.seq, latest.combo);
                                let star_pop = smoothstep(latest.elapsed / 0.055);
                                let star_scale = star_pop * fade_out;
                                if star_scale > 0.02 {
                                    let scaled_pose = StarPose {
                                        scale_x: pose.scale_x * star_scale,
                                        scale_y: pose.scale_y * star_scale,
                                        ..pose
                                    };
                                    paint_hero_star(
                                        cx,
                                        star_cy,
                                        34.0,
                                        true,
                                        rgba_hex(0xFFD166, 1.0),
                                        is_light,
                                        scaled_pose,
                                        window,
                                    );
                                }
                            },
                        )
                        .size_full(),
                    ),
            )
            .child(
                // Borderless stacked typography directly under the hero star
                div()
                    .absolute()
                    .top(px(anchor_y + 12.0 + lift_y))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(3.0))
                    .opacity(text_alpha)
                    .child(
                        div()
                            .text_size(px(15.5))
                            .line_height(px(20.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(title_color)
                            .child("Starred"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .child(crate::assets::github_icon(12.0, repo_color))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .line_height(px(16.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(repo_color)
                                    .child("superultrainc/sup"),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn star_pose_squashes_overshoots_and_settles() {
        let squash = evaluate_star_pose(0.05, 1, 1);
        assert!(squash.scale_y < 0.90, "expected anticipation squash, got {}", squash.scale_y);
        assert!(squash.scale_x > 1.04, "expected horizontal squash widen, got {}", squash.scale_x);

        let peak = evaluate_star_pose(0.20, 1, 1);
        assert!(peak.scale_x > 1.40, "expected elastic pop overshoot, got {}", peak.scale_x);
        assert!(peak.dy < -3.0, "expected upward hop, got {}", peak.dy);
        assert!(peak.flash > 0.1, "expected champagne peak flash, got {}", peak.flash);

        let settled = evaluate_star_pose(CELEBRATION_DURATION_SECS + 0.1, 1, 1);
        assert!((settled.scale_x - 1.0).abs() < 1e-5);
        assert!((settled.scale_y - 1.0).abs() < 1e-5);
        assert!((settled.rotation).abs() < 1e-5);
        assert!((settled.dy).abs() < 1e-5);
    }

    #[test]
    fn vector_star_and_sparkle_paths_build_cleanly() {
        assert!(build_rounded_star_path(50.0, 50.0, 8.0, 0.44, 1.0, 1.0, 0.0, None).is_some());
        assert!(build_rounded_star_path(50.0, 50.0, 8.0, 0.44, 1.5, 1.6, 1.2, Some(1.2)).is_some());
        assert!(build_four_point_sparkle_path(20.0, 20.0, 4.5, 0.4).is_some());
        assert!(build_circle_path(20.0, 20.0, 14.0, Some(1.5)).is_some());
        assert!(build_ribbon_path(20.0, 20.0, 3.0, 1.2, 0.8).is_some());
    }

    #[test]
    fn hash_f32_stays_in_unit_interval_and_varies() {
        let a = hash_f32(1, 0, 10);
        let b = hash_f32(2, 0, 10);
        assert!((0.0..1.0).contains(&a));
        assert!((0.0..1.0).contains(&b));
        assert_ne!(a, b);
    }
}
