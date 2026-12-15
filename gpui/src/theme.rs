//! Complete Rex theme system: all 34 built-in Rex themes (21 Dark + 13 Light),
//! defaulting to Cinder Peak with runtime switching and `~/.cache/sup/theme` persistence.

use std::fs;
use std::sync::{OnceLock, RwLock};

use gpui::Rgba;

use crate::github::cache_dir;
use crate::model::StatusKind;

pub const fn hex(v: u32) -> Rgba {
    Rgba {
        r: ((v >> 16) & 0xff) as f32 / 255.0,
        g: ((v >> 8) & 0xff) as f32 / 255.0,
        b: (v & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

pub fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.0,
    }
}

#[allow(dead_code)]
pub fn with_alpha(c: Rgba, a: f32) -> Rgba {
    Rgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: a.clamp(0.0, 1.0),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RexThemeSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub is_dark: bool,
    pub bg: u32,
    pub fg: u32,
    pub pill: u32,
    pub accent: u32,
    pub red: u32,
    pub green: u32,
    pub yellow: u32,
    pub blue: u32,
    pub magenta: u32,
    pub cyan: u32,
}

impl RexThemeSpec {
    /// Preview swatch palette dots for the Theme Picker modal.
    pub fn swatch_dots(&self) -> [Rgba; 6] {
        [
            hex(self.accent),
            hex(self.red),
            hex(self.green),
            hex(self.yellow),
            hex(self.blue),
            hex(self.cyan),
        ]
    }
}

/// All 34 built-in Rex themes (21 Dark + 13 Light), sampled directly from Rex's palette cards.
pub const REX_THEMES: &[RexThemeSpec] = &[
    // --- Dark Mode (21) ---
    RexThemeSpec {
        id: "cinder-peak",
        name: "Cinder Peak",
        is_dark: true,
        bg: 0x161213,
        fg: 0xe3d6d0,
        pill: 0x392326,
        accent: 0xf75530,
        red: 0xe4483b,
        green: 0x90a469,
        yellow: 0xdf9740,
        blue: 0x857db9,
        magenta: 0xc56c88,
        cyan: 0x8ba79e,
    },
    RexThemeSpec {
        id: "cobalt-foundry",
        name: "Cobalt Foundry",
        is_dark: true,
        bg: 0x12151a,
        fg: 0xd1d8e2,
        pill: 0x223258,
        accent: 0x5e9cff,
        red: 0xd76364,
        green: 0x7fab5c,
        yellow: 0xc59f59,
        blue: 0x5b88db,
        magenta: 0x8f7ac7,
        cyan: 0x5caac2,
    },
    RexThemeSpec {
        id: "ember-hollow",
        name: "Ember Hollow",
        is_dark: true,
        bg: 0x171312,
        fg: 0xe2d8d7,
        pill: 0x3a2b26,
        accent: 0xe58747,
        red: 0xcd6047,
        green: 0x9ba75f,
        yellow: 0xd79f52,
        blue: 0x8794a7,
        magenta: 0xba7d85,
        cyan: 0x8ba696,
    },
    RexThemeSpec {
        id: "heliotrope-haze",
        name: "Heliotrope Haze",
        is_dark: true,
        bg: 0x14111c,
        fg: 0xe6e0fc,
        pill: 0x312553,
        accent: 0xfa64e1,
        red: 0xed5a84,
        green: 0x79df9e,
        yellow: 0xf3c54d,
        blue: 0x778ef6,
        magenta: 0xb973f5,
        cyan: 0x68cae5,
    },
    RexThemeSpec {
        id: "ink-meridian",
        name: "Ink Meridian",
        is_dark: true,
        bg: 0x13161f,
        fg: 0xd9e0f3,
        pill: 0x262f50,
        accent: 0x819df0,
        red: 0xcf5f6d,
        green: 0x7eb780,
        yellow: 0xcaa767,
        blue: 0x6c8be1,
        magenta: 0x987adc,
        cyan: 0x6aaccb,
    },
    RexThemeSpec {
        id: "midnight-tundra",
        name: "Midnight Tundra",
        is_dark: true,
        bg: 0x11141b,
        fg: 0xd9e0ea,
        pill: 0x243142,
        accent: 0x8eafd2,
        red: 0xc9636f,
        green: 0x7eb27a,
        yellow: 0xcca769,
        blue: 0x6e98c9,
        magenta: 0x9580be,
        cyan: 0x73abaf,
    },
    RexThemeSpec {
        id: "misty-forest",
        name: "Misty Forest",
        is_dark: true,
        bg: 0x141915,
        fg: 0xd7ded6,
        pill: 0x2b382e,
        accent: 0x9aba94,
        red: 0xc16d62,
        green: 0x8eb783,
        yellow: 0xbda366,
        blue: 0x739aae,
        magenta: 0x9988af,
        cyan: 0x7caa96,
    },
    RexThemeSpec {
        id: "moss-cathedral",
        name: "Moss Cathedral",
        is_dark: true,
        bg: 0x111610,
        fg: 0xd6e1d0,
        pill: 0x263724,
        accent: 0x93ce83,
        red: 0xc6695d,
        green: 0x77b666,
        yellow: 0xc5aa51,
        blue: 0x6b92b7,
        magenta: 0x947cb3,
        cyan: 0x6db095,
    },
    RexThemeSpec {
        id: "neon-arcade",
        name: "Neon Arcade",
        is_dark: true,
        bg: 0x100f15,
        fg: 0xe5e6ff,
        pill: 0x272741,
        accent: 0xf822dd,
        red: 0xfa355c,
        green: 0x4cdc81,
        yellow: 0xfbc94d,
        blue: 0x5991ff,
        magenta: 0xb568f6,
        cyan: 0x45d2e1,
    },
    RexThemeSpec {
        id: "nocturne-rose",
        name: "Nocturne Rose",
        is_dark: true,
        bg: 0x181317,
        fg: 0xebdae2,
        pill: 0x382832,
        accent: 0xe66e9b,
        red: 0xde5d7a,
        green: 0x8ab286,
        yellow: 0xd2a46e,
        blue: 0x848ace,
        magenta: 0xbb79b7,
        cyan: 0x83ada8,
    },
    RexThemeSpec {
        id: "oxblood-library",
        name: "Oxblood Library",
        is_dark: true,
        bg: 0x171314,
        fg: 0xe5d6cf,
        pill: 0x382426,
        accent: 0xc7594c,
        red: 0xb85148,
        green: 0x8ca466,
        yellow: 0xcc9b53,
        blue: 0x868cae,
        magenta: 0xad7387,
        cyan: 0x87a495,
    },
    RexThemeSpec {
        id: "petrol-lagoon",
        name: "Petrol Lagoon",
        is_dark: true,
        bg: 0x101518,
        fg: 0xd2e4e4,
        pill: 0x1b3337,
        accent: 0x46ceba,
        red: 0xcf6562,
        green: 0x71be7a,
        yellow: 0xc5ab59,
        blue: 0x5e93c4,
        magenta: 0x9080c4,
        cyan: 0x4bbdb2,
    },
    RexThemeSpec {
        id: "phosphor-archive",
        name: "Phosphor Archive",
        is_dark: true,
        bg: 0x0e130d,
        fg: 0xc7e1c6,
        pill: 0x20391b,
        accent: 0x71ef43,
        red: 0xbf9155,
        green: 0x64cd3d,
        yellow: 0xa4d852,
        blue: 0x58b473,
        magenta: 0x90c865,
        cyan: 0x65d8a4,
    },
    RexThemeSpec {
        id: "polar-aurora",
        name: "Polar Aurora",
        is_dark: true,
        bg: 0x101116,
        fg: 0xdee5ef,
        pill: 0x1f2e41,
        accent: 0x7df2ac,
        red: 0xde627a,
        green: 0x5fe08d,
        yellow: 0xddbc5d,
        blue: 0x6999e1,
        magenta: 0x9a7ce9,
        cyan: 0x54cdd4,
    },
    RexThemeSpec {
        id: "roasted-umber",
        name: "Roasted Umber",
        is_dark: true,
        bg: 0x16120f,
        fg: 0xe1d1c2,
        pill: 0x352d22,
        accent: 0xb77f42,
        red: 0xb86747,
        green: 0x8e9f5d,
        yellow: 0xc69951,
        blue: 0x838a9f,
        magenta: 0xa77f88,
        cyan: 0x89a086,
    },
    RexThemeSpec {
        id: "saffron-nightfall",
        name: "Saffron Nightfall",
        is_dark: true,
        bg: 0x14141e,
        fg: 0xdad8d9,
        pill: 0x2e2c42,
        accent: 0xf9b91e,
        red: 0xce6350,
        green: 0x96ac62,
        yellow: 0xf8ba20,
        blue: 0x7485c7,
        magenta: 0xa97cb5,
        cyan: 0x74aca3,
    },
    RexThemeSpec {
        id: "silver-point-dark",
        name: "Silver Point Dark",
        is_dark: true,
        bg: 0x141414,
        fg: 0xd4d4d4,
        pill: 0x2c2c2c,
        accent: 0xf2f2f2,
        red: 0xbababa,
        green: 0x969696,
        yellow: 0xc8c8c8,
        blue: 0x8c8c8c,
        magenta: 0xb0b0b0,
        cyan: 0x9e9e9e,
    },
    RexThemeSpec {
        id: "sonoran-dusk",
        name: "Sonoran Dusk",
        is_dark: true,
        bg: 0x151412,
        fg: 0xe6ded1,
        pill: 0x372f24,
        accent: 0xda9f53,
        red: 0xc2654c,
        green: 0x96a760,
        yellow: 0xcd9b52,
        blue: 0x7e8ea6,
        magenta: 0xad7e97,
        cyan: 0x89a992,
    },
    RexThemeSpec {
        id: "static-noir",
        name: "Static Noir",
        is_dark: true,
        bg: 0x0e0e0e,
        fg: 0xf4f4f4,
        pill: 0x2a2a2a,
        accent: 0xf71312,
        red: 0xf43229,
        green: 0x9fc982,
        yellow: 0xddb757,
        blue: 0x7ea9e3,
        magenta: 0xbc8cc7,
        cyan: 0x7ac8cd,
    },
    RexThemeSpec {
        id: "velvet-dusk",
        name: "Velvet Dusk",
        is_dark: true,
        bg: 0x16131e,
        fg: 0xddd2f2,
        pill: 0x2f2645,
        accent: 0xbb97f0,
        red: 0xcf668a,
        green: 0x80b57d,
        yellow: 0xd1a371,
        blue: 0x798bd5,
        magenta: 0xa67fe0,
        cyan: 0x7eafbd,
    },
    RexThemeSpec {
        id: "whitby-bay",
        name: "Whitby Bay",
        is_dark: true,
        bg: 0x262632,
        fg: 0xf8f8f2,
        pill: 0x3d3f56,
        accent: 0xf6f6ec,
        red: 0xf74440,
        green: 0x59f76e,
        yellow: 0xf3f07f,
        blue: 0xa989fa,
        magenta: 0xf864d5,
        cyan: 0x9bdeed,
    },
    // --- Light Mode (13) ---
    RexThemeSpec {
        id: "merino-light",
        name: "Merino Light",
        is_dark: false,
        bg: 0xffffff,
        fg: 0x0c0d11,
        pill: 0xe9edf7,
        accent: 0x2457ec,
        red: 0xb5202c,
        green: 0x267330,
        yellow: 0xb36800,
        blue: 0x5758a8,
        magenta: 0x6e46db,
        cyan: 0x316e7e,
    },
    RexThemeSpec {
        id: "alpine-milk",
        name: "Alpine Milk",
        is_dark: false,
        bg: 0xf9f9f9,
        fg: 0x212226,
        pill: 0xd3e2f5,
        accent: 0x5285d6,
        red: 0xb14a44,
        green: 0x4d8a50,
        yellow: 0xa17629,
        blue: 0x416fca,
        magenta: 0x7856a3,
        cyan: 0x3f869e,
    },
    RexThemeSpec {
        id: "buttercream-diner",
        name: "Buttercream Diner",
        is_dark: false,
        bg: 0xf9f2d8,
        fg: 0x2f2615,
        pill: 0xeedba1,
        accent: 0xbb5737,
        red: 0xb53c2e,
        green: 0x5f7c3c,
        yellow: 0x986f12,
        blue: 0x4168a0,
        magenta: 0x8b4c81,
        cyan: 0x397e72,
    },
    RexThemeSpec {
        id: "coastal-linen",
        name: "Coastal Linen",
        is_dark: false,
        bg: 0xf8f6ea,
        fg: 0x2d2d2d,
        pill: 0xcbdfe5,
        accent: 0x4285a6,
        red: 0xaf4d41,
        green: 0x5e834a,
        yellow: 0x997424,
        blue: 0x3d69aa,
        magenta: 0x7a508d,
        cyan: 0x3f86a6,
    },
    RexThemeSpec {
        id: "glacier-mint",
        name: "Glacier Mint",
        is_dark: false,
        bg: 0xeff8f5,
        fg: 0x1e2925,
        pill: 0xc7e8d8,
        accent: 0x38a27e,
        red: 0xa84941,
        green: 0x47894f,
        yellow: 0x927323,
        blue: 0x426db9,
        magenta: 0x724f9f,
        cyan: 0x328b87,
    },
    RexThemeSpec {
        id: "lavender-postcard",
        name: "Lavender Postcard",
        is_dark: false,
        bg: 0xf5f2f9,
        fg: 0x292533,
        pill: 0xdbd1f4,
        accent: 0x6a51b6,
        red: 0xb04c4c,
        green: 0x467f48,
        yellow: 0x9b7022,
        blue: 0x4b63bd,
        magenta: 0x764dab,
        cyan: 0x447792,
    },
    RexThemeSpec {
        id: "newsprint-fog",
        name: "Newsprint Fog",
        is_dark: false,
        bg: 0xf0f0ee,
        fg: 0x1d1d1b,
        pill: 0xd8d7d2,
        accent: 0x9b3a29,
        red: 0x993b2c,
        green: 0x5b744e,
        yellow: 0x8a6924,
        blue: 0x4c608b,
        magenta: 0x755773,
        cyan: 0x4a7470,
    },
    RexThemeSpec {
        id: "orchard-breeze",
        name: "Orchard Breeze",
        is_dark: false,
        bg: 0xf5f8ed,
        fg: 0x272f20,
        pill: 0xd3e9bb,
        accent: 0x619845,
        red: 0xae483d,
        green: 0x59883f,
        yellow: 0x957426,
        blue: 0x436dac,
        magenta: 0x7f4c92,
        cyan: 0x3c816e,
    },
    RexThemeSpec {
        id: "peach-veranda",
        name: "Peach Veranda",
        is_dark: false,
        bg: 0xfbf1e8,
        fg: 0x32251d,
        pill: 0xf3d1b5,
        accent: 0xcc7145,
        red: 0xa94834,
        green: 0x5e7f3c,
        yellow: 0x986d1c,
        blue: 0x4365a8,
        magenta: 0x894a84,
        cyan: 0x3a816c,
    },
    RexThemeSpec {
        id: "porcelain-morning",
        name: "Porcelain Morning",
        is_dark: false,
        bg: 0xf7f8fa,
        fg: 0x1b2228,
        pill: 0xccdef6,
        accent: 0x3669d6,
        red: 0xae483f,
        green: 0x458242,
        yellow: 0x977026,
        blue: 0x3462be,
        magenta: 0x744a9e,
        cyan: 0x3a7683,
    },
    RexThemeSpec {
        id: "silver-point-light",
        name: "Silver Point Light",
        is_dark: false,
        bg: 0xf2f2f2,
        fg: 0x111111,
        pill: 0xdedede,
        accent: 0x191919,
        red: 0x454545,
        green: 0x595959,
        yellow: 0x666666,
        blue: 0x4f4f4f,
        magenta: 0x5e5e5e,
        cyan: 0x525252,
    },
    RexThemeSpec {
        id: "sunlit-parchment",
        name: "Sunlit Parchment",
        is_dark: false,
        bg: 0xf6f1de,
        fg: 0x302a1a,
        pill: 0xe7d39e,
        accent: 0xa36623,
        red: 0xa03e2c,
        green: 0x557135,
        yellow: 0x86680f,
        blue: 0x3c629f,
        magenta: 0x804d82,
        cyan: 0x367266,
    },
    RexThemeSpec {
        id: "terracotta-noon",
        name: "Terracotta Noon",
        is_dark: false,
        bg: 0xf6ece2,
        fg: 0x2c2218,
        pill: 0xeaceab,
        accent: 0xab512f,
        red: 0xa5412e,
        green: 0x5e7d37,
        yellow: 0x946d14,
        blue: 0x476297,
        magenta: 0x874c75,
        cyan: 0x3f7c64,
    },
];

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub id: &'static str,
    pub name: &'static str,
    pub is_dark: bool,

    pub bg: Rgba,
    pub surface: Rgba,
    pub surface_alt: Rgba,
    pub surface_hover: Rgba,
    pub row_selected: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub divider: Rgba,

    pub text_bright: Rgba,
    pub text: Rgba,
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
    pub amber_bg: Rgba,
    pub purple: Rgba,
    pub purple_bg: Rgba,
    pub cyan: Rgba,
    pub rose: Rgba,
    pub filter: Rgba,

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
    pub branch_bg: Rgba,
    pub branch_fg: Rgba,
    pub author_band: Rgba,
    pub hunk_bg: Rgba,
    pub thread_bg: Rgba,
    pub thread_border: Rgba,

    pub badge_bg: Rgba,
    pub chip_bg: Rgba,
    pub keycap_bg: Rgba,
}

impl Theme {
    pub fn from_spec(s: &RexThemeSpec) -> Self {
        let bg = hex(s.bg);
        let fg = hex(s.fg);
        let _pill = hex(s.pill);
        let accent = hex(s.accent);
        let red = hex(s.red);
        let green = hex(s.green);
        let amber = hex(s.yellow);
        let blue = hex(s.blue);
        let rose = hex(s.magenta);
        let cyan = hex(s.cyan);

        if s.is_dark {
            let white = hex(0xffffff);
            let surface = mix(bg, fg, 0.042);
            let surface_alt = mix(bg, fg, 0.085);
            let surface_hover = mix(bg, fg, 0.042);
            let row_selected = mix(bg, fg, 0.068);
            let border = mix(bg, fg, 0.12);
            let border_strong = mix(bg, fg, 0.20);
            let divider = mix(bg, fg, 0.048);

            let text_bright = mix(fg, white, 0.40);
            let text = fg;
            let text_secondary = mix(fg, bg, 0.14);
            let muted = mix(fg, bg, 0.27);
            let faint = mix(fg, bg, 0.39);

            let accent_bg = mix(bg, accent, 0.17);
            let green_bright = mix(green, white, 0.18);
            let red_bright = mix(red, white, 0.16);
            let amber_bg = mix(bg, amber, 0.14);
            let purple_bg = mix(bg, blue, 0.15);

            Self {
                id: s.id,
                name: s.name,
                is_dark: true,
                bg,
                surface,
                surface_alt,
                surface_hover,
                row_selected,
                border,
                border_strong,
                divider,
                text_bright,
                text,
                text_secondary,
                muted,
                faint,
                accent,
                accent_bg,
                blue,
                green,
                green_bright,
                red,
                red_bright,
                amber,
                amber_bg,
                purple: blue,
                purple_bg,
                cyan,
                rose,
                filter: accent,
                add_bg: mix(bg, green, 0.085),
                add_emph: mix(bg, green, 0.25),
                add_bar: green,
                add_num: green_bright,
                del_bg: mix(bg, red, 0.085),
                del_emph: mix(bg, red, 0.25),
                del_bar: red,
                del_num: red_bright,
                sep_bg: mix(bg, fg, 0.032),
                sep_fg: muted,
                empty_bg: mix(bg, fg, 0.024),
                branch_bg: mix(bg, blue, 0.15),
                branch_fg: mix(blue, white, 0.18),
                author_band: mix(bg, accent, 0.10),
                hunk_bg: mix(bg, blue, 0.11),
                thread_bg: mix(bg, fg, 0.055),
                thread_border: mix(bg, amber, 0.42),
                badge_bg: mix(bg, fg, 0.08),
                chip_bg: mix(bg, fg, 0.095),
                keycap_bg: mix(bg, fg, 0.095),
            }
        } else {
            let black = hex(0x000000);
            let surface = mix(bg, fg, 0.028);
            let surface_alt = mix(bg, fg, 0.062);
            let surface_hover = mix(bg, fg, 0.032);
            let row_selected = mix(bg, fg, 0.052);
            let border = mix(bg, fg, 0.12);
            let border_strong = mix(bg, fg, 0.22);
            let divider = mix(bg, fg, 0.055);

            let text_bright = mix(fg, black, 0.25);
            let text = fg;
            let text_secondary = mix(fg, bg, 0.14);
            let muted = mix(fg, bg, 0.28);
            let faint = mix(fg, bg, 0.36);

            let accent_bg = mix(bg, accent, 0.12);
            let green_bright = mix(green, black, 0.10);
            let red_bright = mix(red, black, 0.08);
            let amber_bg = mix(bg, amber, 0.12);
            let purple_bg = mix(bg, blue, 0.12);

            Self {
                id: s.id,
                name: s.name,
                is_dark: false,
                bg,
                surface,
                surface_alt,
                surface_hover,
                row_selected,
                border,
                border_strong,
                divider,
                text_bright,
                text,
                text_secondary,
                muted,
                faint,
                accent,
                accent_bg,
                blue,
                green,
                green_bright,
                red,
                red_bright,
                amber,
                amber_bg,
                purple: blue,
                purple_bg,
                cyan,
                rose,
                filter: accent,
                add_bg: mix(bg, green, 0.06),
                add_emph: mix(bg, green, 0.18),
                add_bar: green,
                add_num: green_bright,
                del_bg: mix(bg, red, 0.06),
                del_emph: mix(bg, red, 0.18),
                del_bar: red,
                del_num: red_bright,
                sep_bg: mix(bg, blue, 0.08),
                sep_fg: muted,
                empty_bg: mix(bg, fg, 0.025),
                branch_bg: mix(bg, blue, 0.11),
                branch_fg: blue,
                author_band: mix(bg, accent, 0.08),
                hunk_bg: mix(bg, blue, 0.08),
                thread_bg: mix(bg, fg, 0.04),
                thread_border: mix(bg, amber, 0.45),
                badge_bg: mix(bg, fg, 0.065),
                chip_bg: mix(bg, fg, 0.075),
                keycap_bg: mix(bg, fg, 0.075),
            }
        }
    }

    /// Semantic color for PR list status text (refined typography — no pill or dot).
    pub fn status_color(&self, kind: StatusKind) -> Rgba {
        match kind {
            StatusKind::Draft => self.faint,
            StatusKind::Approved => self.green_bright,
            StatusKind::Denied => self.red_bright,
            StatusKind::Commented => self.purple,
            StatusKind::Review => self.amber,
            StatusKind::Open => self.cyan,
            StatusKind::Pending => self.faint,
            StatusKind::Merging => self.accent,
        }
    }

    pub fn modal_backdrop(&self) -> Rgba {
        if self.is_dark {
            Rgba {
                r: 0.04,
                g: 0.03,
                b: 0.03,
                a: 0.72,
            }
        } else {
            Rgba {
                r: 0.08,
                g: 0.08,
                b: 0.10,
                a: 0.32,
            }
        }
    }
}

pub fn find_theme_spec(query: &str) -> Option<&'static RexThemeSpec> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    REX_THEMES
        .iter()
        .find(|s| s.id == q || s.name.to_lowercase() == q)
        .or_else(|| {
            let slug = q.replace(' ', "-");
            REX_THEMES.iter().find(|s| s.id == slug)
        })
        .or_else(|| {
            REX_THEMES
                .iter()
                .find(|s| s.name.to_lowercase().contains(&q) || s.id.contains(&q))
        })
}

fn theme_pref_path() -> std::path::PathBuf {
    cache_dir().join("theme")
}

fn load_saved_theme() -> Theme {
    if let Ok(env_name) = std::env::var("SUP_THEME")
        && let Some(spec) = find_theme_spec(&env_name)
    {
        return Theme::from_spec(spec);
    }
    if let Ok(saved) = fs::read_to_string(theme_pref_path())
        && let Some(spec) = find_theme_spec(&saved)
    {
        return Theme::from_spec(spec);
    }
    Theme::from_spec(&REX_THEMES[0])
}

fn active_theme_lock() -> &'static RwLock<Theme> {
    static ACTIVE: OnceLock<RwLock<Theme>> = OnceLock::new();
    ACTIVE.get_or_init(|| RwLock::new(load_saved_theme()))
}

/// Returns the currently active Rex theme (cheap `Copy` read).
pub fn current_theme() -> Theme {
    *active_theme_lock().read().unwrap()
}

/// Switches the active Rex theme and persists the choice to `~/.cache/sup/theme`.
pub fn set_theme_by_id(id: &str) -> Option<Theme> {
    let spec = find_theme_spec(id)?;
    let t = Theme::from_spec(spec);
    *active_theme_lock().write().unwrap() = t;
    if std::env::var_os("SUP_THEME").is_none() {
        let _ = fs::write(theme_pref_path(), spec.id);
    }
    Some(t)
}

// ---------------------------------------------------------------------------
// macOS Window Material (Rex-style glass + theme tint layering)
// ---------------------------------------------------------------------------

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WindowMaterialSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub blurred: bool,
    pub dark_alpha: f32,
    pub light_alpha: f32,
}

pub const WINDOW_MATERIALS: [WindowMaterialSpec; 4] = [
    WindowMaterialSpec {
        id: "glass",
        name: "Glass",
        blurred: true,
        dark_alpha: 0.78,
        light_alpha: 0.82,
    },
    WindowMaterialSpec {
        id: "clear-glass",
        name: "Clear Glass",
        blurred: true,
        dark_alpha: 0.64,
        light_alpha: 0.70,
    },
    WindowMaterialSpec {
        id: "subtle-glass",
        name: "Subtle Glass",
        blurred: true,
        dark_alpha: 0.90,
        light_alpha: 0.92,
    },
    WindowMaterialSpec {
        id: "opaque",
        name: "Opaque",
        blurred: false,
        dark_alpha: 1.0,
        light_alpha: 1.0,
    },
];

pub fn find_material_spec(id: &str) -> Option<&'static WindowMaterialSpec> {
    let q = id.trim().to_lowercase();
    WINDOW_MATERIALS
        .iter()
        .find(|m| m.id == q || m.name.to_lowercase() == q)
}

fn material_pref_path() -> std::path::PathBuf {
    cache_dir().join("material")
}

fn load_saved_material() -> &'static WindowMaterialSpec {
    if std::env::var_os("SUP_SCREENSHOT").is_some() {
        return &WINDOW_MATERIALS[3]; // Opaque for headless screenshot captures
    }
    if let Ok(env_id) = std::env::var("SUP_MATERIAL")
        && let Some(spec) = find_material_spec(&env_id)
    {
        return spec;
    }
    if let Ok(saved) = fs::read_to_string(material_pref_path())
        && let Some(spec) = find_material_spec(&saved)
    {
        return spec;
    }
    &WINDOW_MATERIALS[0] // Default: Glass (Rex usesPaneGlass + blendTheme)
}

fn active_material_lock() -> &'static RwLock<&'static WindowMaterialSpec> {
    static ACTIVE: OnceLock<RwLock<&'static WindowMaterialSpec>> = OnceLock::new();
    ACTIVE.get_or_init(|| RwLock::new(load_saved_material()))
}

pub fn current_material() -> &'static WindowMaterialSpec {
    *active_material_lock().read().unwrap()
}

pub fn set_material_by_id(id: &str) -> Option<&'static WindowMaterialSpec> {
    let spec = find_material_spec(id)?;
    *active_material_lock().write().unwrap() = spec;
    if std::env::var_os("SUP_MATERIAL").is_none() {
        let _ = fs::write(material_pref_path(), spec.id);
    }
    Some(spec)
}

pub const TRANSPARENT: Rgba = Rgba {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.0,
};

impl Theme {
    /// Single translucent theme wash layered over macOS's behind-window blur material.
    pub fn window_bg(&self) -> Rgba {
        let m = current_material();
        let a = if self.is_dark {
            m.dark_alpha
        } else {
            m.light_alpha
        };
        with_alpha(self.bg, a)
    }

    /// Subtle frosted surface for top-bar segmented controls & inputs over glass.
    pub fn chrome_surface(&self) -> Rgba {
        let m = current_material();
        if !m.blurred {
            return self.surface;
        }
        with_alpha(self.surface, if self.is_dark { 0.56 } else { 0.62 })
    }

    /// Translucent selected-row tint so glass breathes gently behind the active row.
    pub fn row_selected_bg(&self) -> Rgba {
        let m = current_material();
        if !m.blurred {
            return self.row_selected;
        }
        with_alpha(self.row_selected, if self.is_dark { 0.64 } else { 0.68 })
    }

    /// Soft hover tint over glass.
    pub fn row_hover_bg(&self) -> Rgba {
        let m = current_material();
        if !m.blurred {
            return self.surface_hover;
        }
        with_alpha(self.surface_hover, if self.is_dark { 0.45 } else { 0.50 })
    }

    /// Subtle translucent strip for the bottom status bar.
    pub fn footer_bg(&self) -> Rgba {
        let m = current_material();
        if !m.blurred {
            return self.surface;
        }
        with_alpha(self.surface, if self.is_dark { 0.52 } else { 0.58 })
    }

    /// Slightly denser glass backdrop for code diffs so syntax colors stay razor sharp.
    pub fn diff_bg(&self) -> Rgba {
        let m = current_material();
        if !m.blurred {
            return self.bg;
        }
        let base = if self.is_dark {
            m.dark_alpha
        } else {
            m.light_alpha
        };
        with_alpha(self.bg, (base + 0.10).min(0.94))
    }
}

/// Parses a GitHub label hex color (e.g. "0e8a16") into subtle palette-harmonized (bg, fg).
pub fn label_colors(hex_str: &str) -> (Rgba, Rgba) {
    let t = current_theme();
    let trimmed = hex_str.trim().trim_start_matches('#');
    let Ok(v) = u32::from_str_radix(trimmed, 16) else {
        return (t.badge_bg, t.text_secondary);
    };
    let raw = hex(v);
    // Harmonize raw GitHub label colors softly toward the active Rex palette so labels never clash
    let c = mix(raw, t.purple, 0.35);
    if t.is_dark {
        let fg = mix(c, t.text_bright, 0.42);
        let bg = mix(t.bg, c, 0.14);
        (bg, fg)
    } else {
        let fg = mix(c, t.text_bright, 0.32);
        let bg = mix(t.bg, c, 0.12);
        (bg, fg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_34_rex_themes_present_and_unique() {
        assert_eq!(REX_THEMES.len(), 34);
        let dark_count = REX_THEMES.iter().filter(|t| t.is_dark).count();
        let light_count = REX_THEMES.iter().filter(|t| !t.is_dark).count();
        assert_eq!(dark_count, 21);
        assert_eq!(light_count, 13);

        let mut ids = std::collections::HashSet::new();
        for spec in REX_THEMES {
            assert!(ids.insert(spec.id), "duplicate theme id: {}", spec.id);
            let t = Theme::from_spec(spec);
            assert_eq!(t.name, spec.name);
        }
        assert_eq!(find_theme_spec("cinder peak").unwrap().id, "cinder-peak");
        assert_eq!(find_theme_spec("merino light").unwrap().id, "merino-light");
        assert_eq!(find_theme_spec("Whitby Bay").unwrap().id, "whitby-bay");
        assert_eq!(find_theme_spec("Terracotta Noon").unwrap().id, "terracotta-noon");
    }
}
