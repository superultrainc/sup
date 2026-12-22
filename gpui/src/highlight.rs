//! Desktop glue for the shared highlighter: theme colors in, GPUI colors out.

use gpui::Rgba;
use sup_core::diffparse::{DiffFile, HighlightSpan};
use sup_core::highlight::Palette;

use crate::theme::current_theme;

fn rgba_to_u8(c: Rgba) -> [u8; 4] {
    [c.r, c.g, c.b, c.a].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// Highlights every file with the current theme's token colors.
pub fn highlight_files(files: &mut [DiffFile]) {
    let t = current_theme();
    sup_core::highlight::highlight_files(files, Palette::soft(t.is_dark, rgba_to_u8(t.faint)));
}

pub fn span_color(s: &HighlightSpan) -> Rgba {
    let [r, g, b, a] = s.rgba.map(|v| v as f32 / 255.0);
    Rgba { r, g, b, a }
}
