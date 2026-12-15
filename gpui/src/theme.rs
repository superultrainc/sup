//! Cinder Peak dark theme palette — warm obsidian charcoal surfaces, warm alabaster typography,
//! terracotta-vermilion accent, sage green, ochre amber, periwinkle, dusty rose, and seafoam teal.

use gpui::{Hsla, Rgba, rgb};

use crate::model::StatusKind;

pub const fn hex(v: u32) -> Rgba {
    Rgba {
        r: ((v >> 16) & 0xff) as f32 / 255.0,
        g: ((v >> 8) & 0xff) as f32 / 255.0,
        b: (v & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub bg: Rgba,
    pub surface: Rgba,
    pub surface_alt: Rgba,
    pub surface_hover: Rgba,
    pub row_selected: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub divider: Rgba,

    pub text: Rgba,
    pub text_bright: Rgba,
    pub text_secondary: Rgba,
    pub muted: Rgba,
    pub faint: Rgba,

    pub accent: Rgba,
    pub accent_bg: Rgba,
    pub blue: Rgba,
    pub green: Rgba,
    pub green_bright: Rgba,
    pub red: Rgba,
    pub red_bright: Rgba,
    pub amber: Rgba,
    pub amber_bright: Rgba,
    pub cyan: Rgba,
    pub purple: Rgba,
    pub rose: Rgba,
    pub filter: Rgba,

    pub chip_bg: Rgba,
    pub branch_fg: Rgba,
    pub branch_bg: Rgba,
    pub list_branch: Rgba,
    pub list_branch_sel: Rgba,

    // Diff palette tuned for Cinder Peak
    pub add_bg: Rgba,
    pub add_emph: Rgba,
    pub add_bar: Rgba,
    pub add_num: Rgba,
    pub del_bg: Rgba,
    pub del_emph: Rgba,
    pub del_bar: Rgba,
    pub del_num: Rgba,
    pub sep_bg: Rgba,
    pub sep_fg: Rgba,
    pub empty_bg: Rgba,
    pub thread_border: Rgba,
    pub author_band: Rgba,
}

pub const DARK: Theme = Theme {
    bg: hex(0x141212),
    surface: hex(0x1a1717),
    surface_alt: hex(0x231e1f),
    surface_hover: hex(0x1e1a1b),
    row_selected: hex(0x271e20),
    border: hex(0x31292a),
    border_strong: hex(0x473c3d),
    divider: hex(0x221d1e),

    text: hex(0xe3d6d0),
    text_bright: hex(0xf3eae6),
    text_secondary: hex(0xc9bab3),
    muted: hex(0x9a8c86),
    faint: hex(0x6d615c),

    accent: hex(0xf75530),
    accent_bg: hex(0x382225),
    blue: hex(0x847dbb),
    green: hex(0x91a367),
    green_bright: hex(0xaec280),
    red: hex(0xe74a36),
    red_bright: hex(0xf46d5b),
    amber: hex(0xe29543),
    amber_bright: hex(0xf0ad62),
    cyan: hex(0x8ba99e),
    purple: hex(0x9a93d1),
    rose: hex(0xc36e88),
    filter: hex(0xe29543),

    chip_bg: hex(0x2a2324),
    branch_fg: hex(0xa39cd8),
    branch_bg: hex(0x221f2d),
    list_branch: hex(0x9790cc),
    list_branch_sel: hex(0xb7b1e6),

    add_bg: hex(0x1d2318),
    add_emph: hex(0x313e24),
    add_bar: hex(0x91a367),
    add_num: hex(0xaec280),
    del_bg: hex(0x2d1818),
    del_emph: hex(0x542624),
    del_bar: hex(0xe74a36),
    del_num: hex(0xf47a6a),
    sep_bg: hex(0x1c1819),
    sep_fg: hex(0x9a8c86),
    empty_bg: hex(0x181516),
    thread_border: hex(0xe29543),
    author_band: hex(0x2b1e20),
};

impl Theme {
    /// Returns `(dot_and_fg, pill_bg, subtle_border)` for a PR status badge.
    pub fn status_colors(&self, kind: StatusKind) -> (Rgba, Rgba, Rgba) {
        match kind {
            StatusKind::Approved => (hex(0xa3b774), hex(0x1f251a), hex(0x313b27)),
            StatusKind::Denied => (hex(0xed6350), hex(0x2e1918), hex(0x4b2623)),
            StatusKind::Review => (hex(0xe8a154), hex(0x2b2116), hex(0x473521)),
            StatusKind::Commented => (hex(0x93b4a8), hex(0x1b2422), hex(0x2c3c38)),
            StatusKind::Open => (hex(0x9d96d4), hex(0x1f1d2c), hex(0x34314a)),
            StatusKind::Draft => (hex(0xa89b94), hex(0x231f1f), hex(0x362f2f)),
            StatusKind::Pending => (hex(0x7c706b), hex(0x1d191a), hex(0x2d2728)),
            StatusKind::Merging => (hex(0xd17e97), hex(0x2b1c22), hex(0x472c37)),
        }
    }

    pub fn modal_backdrop(&self) -> Hsla {
        gpui::hsla(0.0, 0.08, 0.04, 0.68)
    }
}

/// Parses a 6-char hex color (without `#`) into (bg, readable fg).
pub fn label_colors(hex_str: &str) -> (Rgba, Rgba) {
    let trimmed = hex_str.trim_start_matches('#');
    if trimmed.len() == 6
        && let Ok(v) = u32::from_str_radix(trimmed, 16)
    {
        let r = ((v >> 16) & 0xff) as i32;
        let g = ((v >> 8) & 0xff) as i32;
        let b = (v & 0xff) as i32;
        let luma = (r * 299 + g * 587 + b * 114) / 1000;
        let fg = if luma > 150 {
            rgb(0x1a1717)
        } else {
            rgb(0xf5efec)
        };
        return (rgb(v), fg);
    }
    (DARK.chip_bg, DARK.text)
}
