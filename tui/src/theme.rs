//! GitHub's light and dark palettes, pre-blended onto the page background.

use std::sync::atomic::{AtomicBool, Ordering};

use sup_core::highlight::Palette;

use crate::style::{Color, rgb};

pub struct Theme {
    pub add_bg: Color,
    pub add_emph: Color,
    pub add_bar: Color,
    pub add_num: Color,
    pub del_bg: Color,
    pub del_emph: Color,
    pub del_bar: Color,
    pub del_num: Color,
    pub sep_bg: Color,
    pub sep_fg: Color,
    pub num_fg: Color,
    pub empty_bg: Color,
    pub divider: Color,
    pub border: Color,
    pub thread_border: Color,
    pub text: Color,
    pub muted: Color,
    pub chip_bg: Color,
    pub branch_fg: Color,
    pub branch_bg: Color,
    /// Selected row in the file tree.
    pub sel_bg: Color,
    /// Active tab underline.
    pub accent: Color,
    /// Page background that transparent images blend onto.
    pub page: (u8, u8, u8),
    pub code: Palette,
}

const fn px(hex: u32) -> [u8; 4] {
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255]
}

static DARK: Theme = Theme {
    add_bg: rgb(0x12261e),
    add_emph: rgb(0x1f5a32),
    add_bar: rgb(0x3fb950),
    add_num: rgb(0x7ee2a8),
    del_bg: rgb(0x2a1418),
    del_emph: rgb(0x6e2229),
    del_bar: rgb(0xf85149),
    del_num: rgb(0xffa198),
    sep_bg: rgb(0x161b22),
    sep_fg: rgb(0x8b949e),
    num_fg: rgb(0x6e7681),
    empty_bg: rgb(0x14181f),
    divider: rgb(0x30363d),
    border: rgb(0x3d444d),
    thread_border: rgb(0xd29922),
    text: rgb(0xe6edf3),
    muted: rgb(0x8b949e),
    chip_bg: rgb(0x30363d),
    branch_fg: rgb(0x58a6ff),
    branch_bg: rgb(0x121d2f),
    sel_bg: rgb(0x161b22),
    accent: rgb(0xf78166),
    page: (13, 17, 23),
    code: Palette {
        keyword: px(0xff7b72),
        ty: px(0xffa657),
        string: px(0xa5d6ff),
        comment: px(0x8b949e),
        number: px(0x79c0ff),
        function: px(0xd2a8ff),
        attribute: px(0x79c0ff),
        property: px(0x79c0ff),
        constant: px(0x79c0ff),
        tag: px(0x7ee787),
    },
};

static LIGHT: Theme = Theme {
    add_bg: rgb(0xe6ffec),
    add_emph: rgb(0xabf2bc),
    add_bar: rgb(0x1a7f37),
    add_num: rgb(0x1a7f37),
    del_bg: rgb(0xffebe9),
    del_emph: rgb(0xffc1bf),
    del_bar: rgb(0xcf222e),
    del_num: rgb(0xcf222e),
    sep_bg: rgb(0xf6f8fa),
    sep_fg: rgb(0x57606a),
    num_fg: rgb(0x8c959f),
    empty_bg: rgb(0xf6f8fa),
    divider: rgb(0xd0d7de),
    border: rgb(0xd0d7de),
    thread_border: rgb(0xbf8700),
    text: rgb(0x1f2328),
    muted: rgb(0x59636e),
    chip_bg: rgb(0xd1d9e0),
    branch_fg: rgb(0x0969da),
    branch_bg: rgb(0xddf4ff),
    sel_bg: rgb(0xf6f8fa),
    accent: rgb(0xfd8c73),
    page: (255, 255, 255),
    code: Palette {
        keyword: px(0xcf222e),
        ty: px(0x953800),
        string: px(0x0a3069),
        comment: px(0x57606a),
        number: px(0x0550ae),
        function: px(0x6639ba),
        attribute: px(0x0550ae),
        property: px(0x0550ae),
        constant: px(0x0550ae),
        tag: px(0x116329),
    },
};

static IS_LIGHT: AtomicBool = AtomicBool::new(false);

/// Resolved once at startup; asking the terminal mid-run would garble input.
pub fn set_light(light: bool) {
    IS_LIGHT.store(light, Ordering::Relaxed);
}

pub fn is_light() -> bool {
    IS_LIGHT.load(Ordering::Relaxed)
}

pub fn theme() -> &'static Theme {
    if is_light() { &LIGHT } else { &DARK }
}
