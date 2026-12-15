//! Embedded SVG assets (official `sup` logo & minimal vector icons) and GPU-animated loader helper.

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

pub struct SupAssets;

impl AssetSource for SupAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let bytes = match path {
            "sup-logo.svg" => Some(SUP_LOGO_SVG),
            "icons/loader.svg" => Some(LOADER_SVG),
            "icons/search.svg" => Some(SEARCH_SVG),
            "icons/refresh.svg" => Some(REFRESH_SVG),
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

/// Crisp 16px-grid vector search magnifier icon.
pub fn search_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/search.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}

/// Crisp 16px-grid vector refresh arrow icon.
pub fn refresh_icon(size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/refresh.svg")
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .text_color(color)
}
