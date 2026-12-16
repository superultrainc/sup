//! Embedded SVG assets (official `sup` logo & minimal 16px-grid vector icons) and GPU-animated loader.

use std::borrow::Cow;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, AssetSource, IntoElement, ParentElement, RenderImage,
    Result, Rgba, SharedString, Styled, div, img, px, svg,
};
use image::{Frame, RgbaImage};
use smallvec::SmallVec;

const SUP_LOGO_SVG: &[u8] = include_bytes!("../../sup-negative.svg");
const SUP_LOGO_MASK_2X: &[u8] = include_bytes!("../assets/sup-logo-mask-2x.png");

const LOADER_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M8 2.25A5.75 5.75 0 1 1 2.25 8" stroke="#FFFFFF" stroke-width="1.6" stroke-linecap="round"/>
</svg>"##;

const SEARCH_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<circle cx="7.25" cy="7.25" r="4.75" stroke="#FFFFFF" stroke-width="1.4"/>
<path d="M10.8 10.8L13.75 13.75" stroke="#FFFFFF" stroke-width="1.4" stroke-linecap="round"/>
</svg>"##;

const REFRESH_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M13.25 8A5.25 5.25 0 1 1 11.7 4.28M13.25 2.75V5.5H10.5" stroke="#FFFFFF" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##;

const THEME_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<circle cx="8" cy="8" r="5.5" stroke="#FFFFFF" stroke-width="1.35"/>
<path d="M8 2.5A5.5 5.5 0 0 1 8 13.5V2.5Z" fill="#FFFFFF"/>
</svg>"##;

const COPY_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<rect x="5.5" y="5.5" width="7.5" height="7.5" rx="1.5" stroke="#FFFFFF" stroke-width="1.3"/>
<path d="M10.5 5.5V4.25C10.5 3.56 9.94 3 9.25 3H4.25C3.56 3 3 3.56 3 4.25V9.25C3 9.94 3.56 10.5 4.25 10.5H5.5" stroke="#FFFFFF" stroke-width="1.3" stroke-linecap="round"/>
</svg>"##;

const EXTERNAL_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M6.5 3.5H4.25C3.56 3.5 3 4.06 3 4.75V11.75C3 12.44 3.56 13 4.25 13H11.25C11.94 13 12.5 12.44 12.5 11.75V9.5" stroke="#FFFFFF" stroke-width="1.3" stroke-linecap="round"/>
<path d="M9.25 3H13V6.75M13 3L7.5 8.5" stroke="#FFFFFF" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##;

const CHEVRON_DOWN_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M4.25 6.25L8 10L11.75 6.25" stroke="#FFFFFF" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##;

const CHEVRON_UP_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M4.25 9.75L8 6L11.75 9.75" stroke="#FFFFFF" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##;

const X_MARK_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M4.5 4.5L11.5 11.5M11.5 4.5L4.5 11.5" stroke="#FFFFFF" stroke-width="1.5" stroke-linecap="round"/>
</svg>"##;

const CHECK_MARK_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M3.5 8.5L6.5 11.5L12.5 4.75" stroke="#FFFFFF" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##;

const EXPAND_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M9.5 3.5H12.5V6.5M6.5 12.5H3.5V9.5M12.5 3.5L8.75 7.25M3.5 12.5L7.25 8.75" stroke="#FFFFFF" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##;

const COMMENT_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M3 3.75H13V10.75H6.5L3.5 13.25V10.75H3V3.75Z" stroke="#FFFFFF" stroke-width="1.35" stroke-linejoin="round"/>
</svg>"##;

const SORT_ARROWS_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M5.25 6.25L8 3.5L10.75 6.25M5.25 9.75L8 12.5L10.75 9.75" stroke="#FFFFFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##;

const GITHUB_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<path fill-rule="evenodd" clip-rule="evenodd" d="M8 1.5C4.41 1.5 1.5 4.41 1.5 8C1.5 10.87 3.36 13.31 5.95 14.17C6.27 14.23 6.39 14.03 6.39 13.86C6.39 13.7 6.38 13.19 6.38 12.64C4.57 13.03 4.19 11.87 4.19 11.87C3.89 11.12 3.47 10.92 3.47 10.92C2.88 10.52 3.51 10.53 3.51 10.53C4.16 10.58 4.51 11.2 4.51 11.2C5.09 12.19 6.03 11.9 6.41 11.74C6.47 11.32 6.64 11.03 6.82 10.87C5.38 10.71 3.87 10.15 3.87 7.66C3.87 6.95 4.12 6.37 4.54 5.92C4.47 5.75 4.25 5.09 4.6 4.2C4.6 4.2 5.15 4.02 6.39 4.86C6.91 4.72 7.46 4.64 8.01 4.64C8.56 4.64 9.11 4.72 9.63 4.86C10.87 4.02 11.42 4.2 11.42 4.2C11.77 5.09 11.55 5.75 11.48 5.92C11.9 6.37 12.15 6.95 12.15 7.66C12.15 10.16 10.63 10.71 9.19 10.87C9.42 11.07 9.62 11.46 9.62 12.07C9.62 12.94 9.61 13.64 9.61 13.86C9.61 14.03 9.73 14.24 10.06 14.17C12.64 13.31 14.5 10.87 14.5 8C14.5 4.41 11.59 1.5 8 1.5Z" fill="#FFFFFF"/>
</svg>"##;

const ARROW_LEFT_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M12.75 8H3.5M7.25 4.25L3.5 8L7.25 11.75" stroke="#FFFFFF" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##;

const SLASH_KEY_SVG: &[u8] = br##"<svg width="12" height="12" viewBox="0 0 12 12" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M7.35 2.4L4.65 9.6" stroke="#FFFFFF" stroke-width="1.25" stroke-linecap="round"/>
</svg>"##;

const DRAFT_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<circle cx="8" cy="8" r="5.5" stroke="#FFFFFF" stroke-width="1.4" stroke-dasharray="2.4 2.1" stroke-linecap="round"/>
</svg>"##;

const STAR_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M8 2.2L9.75 5.75L13.65 6.32L10.82 9.08L11.49 12.97L8 11.13L4.51 12.97L5.18 9.08L2.35 6.32L6.25 5.75L8 2.2Z" stroke="#FFFFFF" stroke-width="1.35" stroke-linejoin="round"/>
</svg>"##;

const STAR_FILLED_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<path d="M8 2.1L9.82 5.78L13.88 6.37L10.94 9.23L11.63 13.27L8 11.36L4.37 13.27L5.06 9.23L2.12 6.37L6.18 5.78L8 2.1Z" fill="#FFFFFF"/>
</svg>"##;

pub struct SupAssets;

impl AssetSource for SupAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let bytes = match path {
            "sup-logo.svg" => Some(SUP_LOGO_SVG),
            "icons/loader.svg" => Some(LOADER_SVG),
            "icons/search.svg" => Some(SEARCH_SVG),
            "icons/refresh.svg" => Some(REFRESH_SVG),
            "icons/theme.svg" => Some(THEME_SVG),
            "icons/copy.svg" => Some(COPY_SVG),
            "icons/external.svg" => Some(EXTERNAL_SVG),
            "icons/chevron-down.svg" => Some(CHEVRON_DOWN_SVG),
            "icons/chevron-up.svg" => Some(CHEVRON_UP_SVG),
            "icons/x-mark.svg" => Some(X_MARK_SVG),
            "icons/check-mark.svg" => Some(CHECK_MARK_SVG),
            "icons/expand.svg" => Some(EXPAND_SVG),
            "icons/comment.svg" => Some(COMMENT_SVG),
            "icons/sort-arrows.svg" => Some(SORT_ARROWS_SVG),
            "icons/github.svg" => Some(GITHUB_SVG),
            "icons/arrow-left.svg" => Some(ARROW_LEFT_SVG),
            "icons/slash-key.svg" => Some(SLASH_KEY_SVG),
            "icons/draft.svg" => Some(DRAFT_SVG),
            "icons/star.svg" => Some(STAR_SVG),
            "icons/star-filled.svg" => Some(STAR_FILLED_SVG),
            _ => None,
        };
        Ok(bytes.map(Cow::Borrowed))
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(vec![
            "sup-logo.svg".into(),
            "icons/loader.svg".into(),
            "icons/search.svg".into(),
            "icons/refresh.svg".into(),
            "icons/theme.svg".into(),
            "icons/copy.svg".into(),
            "icons/external.svg".into(),
            "icons/chevron-down.svg".into(),
            "icons/chevron-up.svg".into(),
            "icons/x-mark.svg".into(),
            "icons/check-mark.svg".into(),
            "icons/expand.svg".into(),
            "icons/comment.svg".into(),
            "icons/sort-arrows.svg".into(),
            "icons/github.svg".into(),
            "icons/arrow-left.svg".into(),
            "icons/slash-key.svg".into(),
            "icons/draft.svg".into(),
            "icons/star.svg".into(),
            "icons/star-filled.svg".into(),
        ])
    }
}

/// Official `sup` vector logo (aspect ratio 294:136), tinted to `color`.
pub fn sup_logo(height: f32, color: Rgba) -> impl IntoElement {
    let width = height * (294.0 / 136.0);
    svg()
        .path("sup-logo.svg")
        .w(px(width))
        .h(px(height))
        .flex_none()
        .text_color(color)
}

/// Decoded normalized 2× Retina alpha mask of `sup-negative.svg` (`113 × 54` with `2px` pad = `25pt` glyph).
struct LogoMask {
    w: usize,
    h: usize,
    alpha: Vec<f32>,
}

fn sup_logo_mask() -> &'static LogoMask {
    static MASK: OnceLock<LogoMask> = OnceLock::new();
    MASK.get_or_init(|| {
        let gray = image::load_from_memory(SUP_LOGO_MASK_2X)
            .expect("embedded sup-logo-mask-2x.png must decode")
            .to_luma8();
        let (w, h) = (gray.width() as usize, gray.height() as usize);
        let alpha = gray.as_raw().iter().map(|&v| v as f32 / 255.0).collect();
        LogoMask { w, h, alpha }
    })
}

/// Builds a theme-calibrated, 1:1 Retina physical dark-debossed glass `RenderImage` for the `Sup`
/// titlebar mark: single upper-left light source (azimuth ~327°), razor-sharp `0.5pt` (`1px @2x`)
/// directional inner top-left wall shadow, deep recessed cavity floor, and strictly directional
/// `0.5pt` lower-right refractive bevel lip with zero blur and zero shaka-finger ghosting.
fn build_debossed_logo_image(
    is_dark: bool,
    bg: Rgba,
    fg: Rgba,
) -> Arc<RenderImage> {
    let m = sup_logo_mask();
    let (w, h) = (m.w, m.h);
    let sample = |x: isize, y: isize| -> f32 {
        if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
            0.0
        } else {
            m.alpha[y as usize * w + x as usize]
        }
    };

    // Light vector from upper-left pointing down-right (~33° left of vertical)
    let (lx, ly) = (0.52_f32, 0.854_f32);
    let bg_rgb = [bg.r * 255.0, bg.g * 255.0, bg.b * 255.0];
    let fg_rgb = [fg.r * 255.0, fg.g * 255.0, fg.b * 255.0];

    let mut rgba = RgbaImage::new(w as u32, h as u32);
    let raw = rgba.as_mut();

    for y in 0..h {
        let yi = y as isize;
        let y_norm = y as f32 / (h.saturating_sub(1).max(1) as f32);
        for x in 0..w {
            let xi = x as isize;
            let a = sample(xi, yi);

            // Inward boundary normal via central difference at exact 1px (= 0.5pt)
            let gx = 0.5 * (sample(xi + 1, yi) - sample(xi - 1, yi));
            let gy = 0.5 * (sample(xi, yi + 1) - sample(xi, yi - 1));
            let mag = (gx * gx + gy * gy).sqrt() + 1e-6;
            let (nx, ny) = (gx / mag, gy / mag);

            let dot = nx * lx + ny * ly;
            let dir_ul = dot.clamp(0.0, 1.0);
            let dir_br = (-dot).clamp(0.0, 1.0);

            // Upper-left 0.5pt (1 Retina px) inner wall shadow, strictly inside glyph mask
            let ul_neighbor = 0.65 * sample(xi, yi - 1) + 0.35 * sample(xi - 1, yi);
            let inner_shadow = a * (1.0 - ul_neighbor).clamp(0.0, 1.0) * dir_ul.powf(0.85);

            // Single 0.5pt (1 Retina px) directional lower-right refractive bevel lip — never 2px thick,
            // fades smoothly to zero on top/left/perpendicular edges so thin shaka fingers stay crisp!
            let edge_br_out = (1.0 - a) * (0.70 * sample(xi, yi - 1) + 0.30 * sample(xi - 1, yi));
            let br_bevel = edge_br_out * dir_br.powf(1.35);

            let (mut or, mut og, mut ob, mut oa) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
            let mut over = |rgb: [f32; 3], sa: f32| {
                let sa = sa.clamp(0.0, 1.0);
                if sa <= 0.0 {
                    return;
                }
                let na = sa + oa * (1.0 - sa);
                let inv = 1.0 / na.max(1e-6);
                or = (rgb[0] * sa + or * oa * (1.0 - sa)) * inv;
                og = (rgb[1] * sa + og * oa * (1.0 - sa)) * inv;
                ob = (rgb[2] * sa + ob * oa * (1.0 - sa)) * inv;
                oa = na;
            };

            if is_dark {
                // Deep dark recessed cavity floor (#0F1716 over Moss Cathedral) + crisp 0.5pt upper-left
                // inner shadow + single 0.5pt directional lower-right sage-glass catch-light (~46%)
                let floor_rgb = [bg_rgb[0] * 0.44, bg_rgb[1] * 0.50, bg_rgb[2] * 0.48];
                let hi_rgb = [
                    0.48 * 255.0 + 0.52 * fg_rgb[0],
                    0.48 * 255.0 + 0.52 * fg_rgb[1],
                    0.48 * 255.0 + 0.52 * fg_rgb[2],
                ];
                over(hi_rgb, br_bevel * 0.46);
                over(floor_rgb, a * (0.76 - 0.02 * y_norm));
                over([0.0, 0.0, 0.0], inner_shadow * 0.65);
            } else {
                // Matte slate recessed cavity floor (~#868E93) + crisp 0.5pt dark upper-left inner wall
                // + single 0.5pt directional lower-right bright glass catch-light (~74%)
                let floor_rgb = [fg_rgb[0] * 0.85, fg_rgb[1] * 0.88, fg_rgb[2] * 0.90];
                let hi_rgb = [248.0, 250.0, 251.0];
                over(hi_rgb, br_bevel * 0.74);
                over(floor_rgb, a * (0.48 - 0.02 * y_norm));
                over([24.0, 30.0, 34.0], inner_shadow * 0.68);
            }

            // GPUI Metal atlas expects BGRA pixel order
            let idx = (y * w + x) * 4;
            raw[idx] = ob.clamp(0.0, 255.0).round() as u8;
            raw[idx + 1] = og.clamp(0.0, 255.0).round() as u8;
            raw[idx + 2] = or.clamp(0.0, 255.0).round() as u8;
            raw[idx + 3] = (oa * 255.0).clamp(0.0, 255.0).round() as u8;
        }
    }

    let frames = SmallVec::from_elem(Frame::new(rgba), 1);
    Arc::new(RenderImage::new(frames))
}

fn dropped_logos() -> &'static Mutex<Vec<Arc<RenderImage>>> {
    static DROPPED: OnceLock<Mutex<Vec<Arc<RenderImage>>>> = OnceLock::new();
    DROPPED.get_or_init(|| Mutex::new(Vec::new()))
}

/// Drains previous theme-tinted debossed logo textures so `Window::drop_image` can release them
/// from GPUI's Metal atlas (preventing atlas growth when cycling through themes).
pub fn drain_dropped_logo_images() -> Vec<Arc<RenderImage>> {
    let mut guard = dropped_logos().lock().unwrap();
    std::mem::take(&mut *guard)
}

fn cached_debossed_logo() -> Arc<RenderImage> {
    static CACHE: OnceLock<Mutex<Option<(&'static str, bool, Arc<RenderImage>)>>> = OnceLock::new();
    let t = crate::theme::current_theme();
    let mu = CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = mu.lock().unwrap();
    if let Some((id, dark, img_arc)) = guard.as_ref()
        && *id == t.id
        && *dark == t.is_dark
    {
        return img_arc.clone();
    }
    let rendered = build_debossed_logo_image(t.is_dark, t.bg, t.text);
    if let Some((_, _, old)) = guard.replace((t.id, t.is_dark, rendered.clone())) {
        dropped_logos().lock().unwrap().push(old);
    }
    rendered
}

/// Tactile dark-debossed `sup` logo stamped directly into the frosted titlebar glass:
/// cached theme-aware 2× Retina physical cavity shading (0.5pt upper-left inner wall shadow +
/// deep recessed floor + directional 0.5pt lower-right glass catch-light, zero finger ghosting).
pub fn sup_logo_embossed(
    height: f32,
    _is_dark: bool,
    is_glass: bool,
    fallback_color: Rgba,
) -> AnyElement {
    if !is_glass {
        return sup_logo(height, fallback_color).into_any_element();
    }
    // Mask has 2px (1pt @2x) transparent pad on all 4 sides around the exact @2x glyph
    let m = sup_logo_mask();
    let base_glyph_h = (m.h.saturating_sub(4)).max(1) as f32 / 2.0;
    let scale = height / base_glyph_h;
    let img_w = (m.w as f32 / 2.0) * scale;
    let img_h = (m.h as f32 / 2.0) * scale;
    let pad = 1.0 * scale;
    div()
        .w(px(img_w - pad * 2.0))
        .h(px(height))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(
            img(cached_debossed_logo())
                .w(px(img_w))
                .h(px(img_h))
                .flex_none(),
        )
        .into_any_element()
}

/// Crisp 2×4 8-dot Braille rotating loader (`⣾⣽⣻⢿⡿⣟⣯⣷`): 7 lit dots with 1 gap travelling
/// clockwise around the perimeter, phase-locked across all 8 dots via `repeat_synced().with_steps(8)`.
pub fn spinner_icon(id: impl AsRef<str>, size_px: f32, color: Rgba) -> impl IntoElement {
    let id = id.as_ref();
    // Clockwise perimeter ring indices for the 4 rows × 2 columns grid:
    //   row 0: [0, 1]
    //   row 1: [7, 2]
    //   row 2: [6, 3]
    //   row 3: [5, 4]
    const GRID: [[usize; 2]; 4] = [[0, 1], [7, 2], [6, 3], [5, 4]];

    let dot_sz = (size_px * 0.19).max(1.8);
    let gap = (size_px * 0.08).max(1.0);
    let animate = !crate::theme::is_screenshot_mode();

    let mut container = div()
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(gap));

    for (r, row_rings) in GRID.iter().enumerate() {
        let mut row_el = div().flex().flex_row().items_center().gap(px(gap));
        for (c, &ring_idx) in row_rings.iter().enumerate() {
            let dot_id = SharedString::from(format!("{id}-d-{r}-{c}"));
            let dot = div()
                .w(px(dot_sz))
                .h(px(dot_sz))
                .rounded(px(0.5))
                .bg(color);
            if animate {
                row_el = row_el.child(dot.with_animation(
                    dot_id,
                    Animation::new(Duration::from_millis(640))
                        .repeat_synced()
                        .with_steps(8),
                    move |this, delta| {
                        let step = ((delta * 8.0 + 0.01).floor() as usize) % 8;
                        this.opacity(if step == ring_idx { 0.0 } else { 1.0 })
                    },
                ));
            } else {
                // Static preview frame matches the classic 7-of-8 Braille glyph
                row_el = row_el.child(dot.opacity(if ring_idx == 7 { 0.0 } else { 1.0 }));
            }
        }
        container = container.child(row_el);
    }

    container
}

pub fn search_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/search.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

#[allow(dead_code)]
pub fn refresh_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/refresh.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

#[allow(dead_code)]
pub fn theme_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/theme.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

#[allow(dead_code)]
pub fn copy_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/copy.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

#[allow(dead_code)]
pub fn external_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/external.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

pub fn chevron_down_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/chevron-down.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

pub fn chevron_up_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/chevron-up.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

#[allow(dead_code)]
pub fn x_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/x-mark.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

pub fn check_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/check-mark.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

pub fn expand_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/expand.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

pub fn comment_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/comment.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

pub fn sort_arrows_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/sort-arrows.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

pub fn github_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/github.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

pub fn arrow_left_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/arrow-left.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

/// Mathematically centered `/` key glyph so the Search keycap never drifts off-center from font metrics.
pub fn slash_key_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/slash-key.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

pub fn draft_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/draft.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

pub fn star_icon(size_px: f32, color: Rgba, filled: bool) -> impl IntoElement {
    svg()
        .path(if filled {
            "icons/star-filled.svg"
        } else {
            "icons/star.svg"
        })
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}
