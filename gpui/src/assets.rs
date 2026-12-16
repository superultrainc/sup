//! Embedded SVG assets (official `sup` logo & minimal 16px-grid vector icons) and GPU-animated loader.

use std::borrow::Cow;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, AssetSource, IntoElement, ParentElement, Result, Rgba,
    SharedString, Styled, div, px, svg,
};

const SUP_LOGO_SVG: &[u8] = include_bytes!("../../sup-negative.svg");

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
            other => crate::app_icon::APP_ICONS
                .iter()
                .find(|spec| spec.asset_path == other)
                .map(|spec| spec.png),
        };
        Ok(bytes.map(Cow::Borrowed))
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        let mut out: Vec<SharedString> = vec![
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
        ];
        for spec in crate::app_icon::APP_ICONS {
            out.push(spec.asset_path.into());
        }
        Ok(out)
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

/// Crisp glass-etched `sup` logo in the frosted titlebar:
/// razor-sharp 0.5px (1 physical Retina pixel) micro-bevel so thin shaka strokes never ghost.
pub fn sup_logo_embossed(
    height: f32,
    is_dark: bool,
    is_glass: bool,
    fallback_color: Rgba,
) -> AnyElement {
    if !is_glass {
        return sup_logo(height, fallback_color).into_any_element();
    }
    let width = height * (294.0 / 136.0);
    let (top_carve, bottom_hl, body) = if is_dark {
        (
            Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.34 },
            Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.14 },
            Rgba {
                r: fallback_color.r,
                g: fallback_color.g,
                b: fallback_color.b,
                a: 0.62,
            },
        )
    } else {
        (
            Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.10 },
            Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.68 },
            Rgba {
                r: fallback_color.r,
                g: fallback_color.g,
                b: fallback_color.b,
                a: 0.56,
            },
        )
    };
    div()
        .relative()
        .w(px(width))
        .h(px(height))
        .flex_none()
        .child(
            div()
                .absolute()
                .left_0()
                .top(px(-0.5))
                .child(sup_logo(height, top_carve)),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .top(px(0.5))
                .child(sup_logo(height, bottom_hl)),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .child(sup_logo(height, body)),
        )
        .into_any_element()
}

/// Crisp 2×4 8-dot Braille rotating loader (`⣾⣽⣻⢿⡿⣟⣯⣷`): 7 lit dots with 1 gap travelling
/// clockwise around the perimeter, phase-locked across all 8 dots via `repeat_synced().with_steps(8)`.
pub fn spinner_icon(id: &'static str, size_px: f32, color: Rgba) -> impl IntoElement {
    // Clockwise perimeter ring indices for the 4 rows × 2 columns grid:
    //   row 0: [0, 1]
    //   row 1: [7, 2]
    //   row 2: [6, 3]
    //   row 3: [5, 4]
    const GRID: [[usize; 2]; 4] = [[0, 1], [7, 2], [6, 3], [5, 4]];

    let dot_sz = (size_px * 0.19).max(1.8);
    let gap = (size_px * 0.08).max(1.0);
    let animate = std::env::var_os("SUP_SCREENSHOT").is_none();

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
