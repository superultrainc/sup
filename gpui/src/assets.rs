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
