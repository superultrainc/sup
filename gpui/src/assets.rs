//! Embedded SVG assets (official `sup` logo & minimal 16px-grid vector icons) and GPU-animated loader.

use std::borrow::Cow;
use std::time::Duration;

use gpui::{
    AssetSource, IntoElement, Result, Rgba, SharedString, Styled, TimedTransformation,
    Transformation, px, svg,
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

/// Smooth GPU-composited spinning vector loader arc (zero view re-renders).
pub fn spinner_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/loader.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
        .with_timed_transformation(TimedTransformation::rotation(
            Duration::from_millis(850),
            Transformation::default(),
        ))
}

pub fn search_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/search.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

pub fn refresh_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/refresh.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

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
