//! Built-in theme system: 34 themes (21 Dark + 13 Light),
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
pub struct ThemeSpec {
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

impl ThemeSpec {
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

/// All 34 built-in themes (21 Dark + 13 Light).
pub const THEMES: &[ThemeSpec] = &[
    // --- Dark Mode (21) ---
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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
    ThemeSpec {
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

    pub modal_surface: Rgba,
    pub modal_surface_alt: Rgba,
    pub glass_rim: Rgba,
    pub pill: Rgba,
}

impl Theme {
    pub fn from_spec(s: &ThemeSpec) -> Self {
        let bg = hex(s.bg);
        let fg = hex(s.fg);
        let pill = hex(s.pill);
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
                modal_surface: surface,
                modal_surface_alt: surface_alt,
                glass_rim: with_alpha(fg, 0.14),
                pill,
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
            let text_secondary = mix(fg, bg, 0.10);
            let muted = mix(fg, bg, 0.18);
            let faint = mix(fg, bg, 0.28);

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
                modal_surface: surface,
                modal_surface_alt: surface_alt,
                glass_rim: with_alpha(hex(0xffffff), 0.65),
                pill,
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
        let is_glass = current_material().is_glass();
        if self.is_dark {
            Rgba {
                r: 0.02,
                g: 0.02,
                b: 0.03,
                a: if is_glass { 0.40 } else { 0.56 },
            }
        } else {
            Rgba {
                r: 0.06,
                g: 0.07,
                b: 0.10,
                a: if is_glass { 0.18 } else { 0.26 },
            }
        }
    }
}

pub fn find_theme_spec(query: &str) -> Option<&'static ThemeSpec> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    THEMES
        .iter()
        .find(|s| s.id == q || s.name.to_lowercase() == q)
        .or_else(|| {
            let slug = q.replace(' ', "-");
            THEMES.iter().find(|s| s.id == slug)
        })
        .or_else(|| {
            THEMES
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
    Theme::from_spec(&THEMES[0])
}

/// Cached check for `SUP_SCREENSHOT` headless capture mode (avoids per-frame `getenv` scans).
#[inline]
pub fn is_screenshot_mode() -> bool {
    static SCREENSHOT: OnceLock<bool> = OnceLock::new();
    *SCREENSHOT.get_or_init(|| std::env::var_os("SUP_SCREENSHOT").is_some())
}

struct ActiveThemeState {
    base: Theme,
    calibrated: Theme,
    material: &'static WindowMaterialSpec,
}

fn active_theme_state() -> &'static RwLock<ActiveThemeState> {
    static ACTIVE: OnceLock<RwLock<ActiveThemeState>> = OnceLock::new();
    ACTIVE.get_or_init(|| {
        let base = load_saved_theme();
        let material = load_saved_material();
        let calibrated = base.calibrated_for_material(material);
        RwLock::new(ActiveThemeState {
            base,
            calibrated,
            material,
        })
    })
}

/// Returns the currently active theme, pre-calibrated for the active macOS window material.
#[inline]
pub fn current_theme() -> Theme {
    active_theme_state().read().unwrap().calibrated
}

/// Switches the active theme and persists the choice to `~/.cache/sup/theme`.
pub fn set_theme_by_id(id: &str) -> Option<Theme> {
    let spec = find_theme_spec(id)?;
    let base = Theme::from_spec(spec);
    let calibrated = {
        let mut st = active_theme_state().write().unwrap();
        st.base = base;
        st.calibrated = base.calibrated_for_material(st.material);
        st.calibrated
    };
    if std::env::var_os("SUP_THEME").is_none() {
        let _ = fs::write(theme_pref_path(), spec.id);
    }
    Some(calibrated)
}

// ---------------------------------------------------------------------------
// macOS Window Material (Liquid Glass + Sequoia Frosted Glass)
// ---------------------------------------------------------------------------

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MaterialKind {
    /// macOS 26/27 `NSGlassEffectView` (Regular Liquid Glass) with theme tint
    LiquidGlass,
    /// macOS 26/27 `NSGlassEffectView` (Clear Liquid Glass) with lighter theme tint
    LiquidGlassClear,
    /// Un-neutered macOS `NSVisualEffectView` (Sequoia frosted vibrancy + theme blend)
    FrostedGlass,
    /// Fully opaque solid theme
    Opaque,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WindowMaterialSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: MaterialKind,
    /// Alpha of the theme color wash drawn on top of the native macOS material.
    pub dark_wash_alpha: f32,
    pub light_wash_alpha: f32,
    /// Alpha of the `NSGlassEffectView.tintColor` blended natively inside Apple's Liquid Glass.
    pub glass_tint_alpha: f32,
}

impl WindowMaterialSpec {
    pub fn is_glass(&self) -> bool {
        self.kind != MaterialKind::Opaque
    }
}

#[derive(Clone)]
pub struct GlassPillStyle {
    pub fill: gpui::Background,
    /// The whole fill while hovered: `.hover(bg)` replaces the fill instead of tinting it.
    pub hover_fill: gpui::Background,
    pub border: Rgba,
    pub fg: Rgba,
    pub shadow: Vec<gpui::BoxShadow>,
}

pub const WINDOW_MATERIALS: [WindowMaterialSpec; 4] = [
    WindowMaterialSpec {
        id: "liquid-glass",
        name: "Liquid Glass",
        kind: MaterialKind::LiquidGlass,
        // Let macOS's real behind-window Liquid Glass blur breathe clearly through the outer shell
        // (avoid stacking heavy opaque wash on top of heavy tint), while inset panes stay legible.
        dark_wash_alpha: 0.36,
        light_wash_alpha: 0.36,
        glass_tint_alpha: 0.24,
    },
    WindowMaterialSpec {
        id: "liquid-glass-clear",
        name: "Liquid Glass · Clear",
        kind: MaterialKind::LiquidGlassClear,
        dark_wash_alpha: 0.22,
        light_wash_alpha: 0.20,
        glass_tint_alpha: 0.14,
    },
    WindowMaterialSpec {
        id: "frosted-glass",
        name: "Frosted Glass",
        kind: MaterialKind::FrostedGlass,
        dark_wash_alpha: 0.56,
        light_wash_alpha: 0.44,
        glass_tint_alpha: 0.0,
    },
    WindowMaterialSpec {
        id: "opaque",
        name: "Opaque",
        kind: MaterialKind::Opaque,
        dark_wash_alpha: 1.0,
        light_wash_alpha: 1.0,
        glass_tint_alpha: 0.0,
    },
];

pub fn find_material_spec(id: &str) -> Option<&'static WindowMaterialSpec> {
    let q = id.trim().to_lowercase();
    match q.as_str() {
        "glass" => Some(&WINDOW_MATERIALS[0]),
        "clear-glass" | "clear" => Some(&WINDOW_MATERIALS[1]),
        "subtle-glass" | "frosted" => Some(&WINDOW_MATERIALS[2]),
        _ => WINDOW_MATERIALS
            .iter()
            .find(|m| m.id == q || m.name.to_lowercase() == q),
    }
}

fn material_pref_path() -> std::path::PathBuf {
    cache_dir().join("material")
}

fn load_saved_material() -> &'static WindowMaterialSpec {
    if let Ok(env_id) = std::env::var("SUP_MATERIAL")
        && let Some(spec) = find_material_spec(&env_id)
    {
        return spec;
    }
    if is_screenshot_mode() {
        return &WINDOW_MATERIALS[3]; // Opaque for headless offscreen screenshot captures unless SUP_MATERIAL set
    }
    if let Ok(saved) = fs::read_to_string(material_pref_path())
        && let Some(spec) = find_material_spec(&saved)
    {
        return spec;
    }
    &WINDOW_MATERIALS[0] // Default: Liquid Glass
}

#[inline]
pub fn current_material() -> &'static WindowMaterialSpec {
    active_theme_state().read().unwrap().material
}

pub fn set_material_by_id(id: &str) -> Option<&'static WindowMaterialSpec> {
    let spec = find_material_spec(id)?;
    {
        let mut st = active_theme_state().write().unwrap();
        st.material = spec;
        st.calibrated = st.base.calibrated_for_material(spec);
    }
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
    /// Adapts opaque surface & border tokens to luminous translucent glass surfaces
    /// and etched hairlines whenever a macOS glass material is active.
    pub fn calibrated_for_material(mut self, m: &WindowMaterialSpec) -> Self {
        if !m.is_glass() {
            return self;
        }
        let white = hex(0xffffff);
        let black = hex(0x000000);
        if self.is_dark {
            // Harmonize glass surfaces with the active theme's fg & pill tones (e.g. moss-tinted
            // surfaces/dividers/rims in Moss Cathedral, never cold neutral gray).
            let ink = self.text;
            let tint_hi = mix(ink, self.pill, 0.30);
            self.modal_surface = with_alpha(mix(self.bg, self.pill, 0.16), 0.985);
            self.modal_surface_alt = with_alpha(ink, 0.04);
            self.surface = with_alpha(tint_hi, 0.045);
            self.surface_alt = with_alpha(tint_hi, 0.16);
            self.surface_hover = with_alpha(tint_hi, 0.07);
            self.row_selected = with_alpha(mix(self.pill, ink, 0.25), 0.30);
            self.border = with_alpha(ink, 0.12);
            self.border_strong = with_alpha(ink, 0.20);
            self.divider = with_alpha(ink, 0.085);
            self.chip_bg = with_alpha(tint_hi, 0.11);
            self.badge_bg = with_alpha(tint_hi, 0.11);
            self.keycap_bg = with_alpha(tint_hi, 0.11);
            self.accent_bg = with_alpha(self.accent, 0.20);
            self.amber_bg = with_alpha(self.amber, 0.17);
            self.purple_bg = with_alpha(self.purple, 0.17);
            self.branch_bg = with_alpha(self.blue, 0.17);
            self.add_bg = with_alpha(self.green, 0.12);
            self.add_emph = with_alpha(self.green, 0.27);
            self.del_bg = with_alpha(self.red, 0.11);
            self.del_emph = with_alpha(self.red, 0.26);
            self.hunk_bg = with_alpha(self.blue, 0.11);
            self.sep_bg = with_alpha(ink, 0.05);
            self.empty_bg = with_alpha(black, 0.12);
            self.thread_bg = with_alpha(mix(self.bg, self.pill, 0.22), 0.72);
            self.glass_rim = with_alpha(ink, 0.19);
        } else {
            self.modal_surface = with_alpha(mix(self.bg, white, 0.55), 0.985);
            self.modal_surface_alt = with_alpha(self.text, 0.03);
            self.surface = with_alpha(self.text, 0.03);
            self.surface_alt = with_alpha(mix(self.bg, white, 0.65), 0.92);
            self.surface_hover = with_alpha(self.text, 0.045);
            self.row_selected = with_alpha(mix(self.bg, white, 0.72), 0.98);
            self.border = with_alpha(self.text, 0.09);
            self.border_strong = with_alpha(self.text, 0.16);
            self.divider = with_alpha(self.text, 0.06);
            self.chip_bg = with_alpha(self.text, 0.06);
            self.badge_bg = with_alpha(self.text, 0.06);
            self.keycap_bg = with_alpha(self.text, 0.065);
            self.accent_bg = with_alpha(self.accent, 0.13);
            self.amber_bg = with_alpha(self.amber, 0.13);
            self.purple_bg = with_alpha(self.purple, 0.13);
            self.branch_bg = with_alpha(self.blue, 0.12);
            self.add_bg = with_alpha(self.green, 0.10);
            self.add_emph = with_alpha(self.green, 0.22);
            self.del_bg = with_alpha(self.red, 0.09);
            self.del_emph = with_alpha(self.red, 0.21);
            self.hunk_bg = with_alpha(self.blue, 0.09);
            self.sep_bg = with_alpha(self.text, 0.045);
            self.empty_bg = with_alpha(self.text, 0.03);
            self.thread_bg = with_alpha(mix(self.bg, white, 0.60), 0.80);
            self.glass_rim = with_alpha(white, 0.90);
        }
        self
    }

    /// Translucent theme wash color for the outer window shell over macOS `NSVisualEffectMaterial::Sidebar`.
    pub fn shell_wash_color(&self) -> Rgba {
        let m = current_material();
        if !m.is_glass() {
            return self.bg;
        }
        if self.is_dark {
            let a = match m.kind {
                MaterialKind::LiquidGlassClear => 0.62,
                MaterialKind::FrostedGlass => 0.82,
                _ => 0.78,
            };
            with_alpha(mix(self.bg, self.pill, 0.30), a)
        } else {
            let a = match m.kind {
                MaterialKind::LiquidGlassClear => 0.42,
                MaterialKind::FrostedGlass => 0.66,
                _ => 0.56,
            };
            with_alpha(mix(self.bg, hex(0xe8ecf1), 0.35), a)
        }
    }

    /// Native `NSGlassEffectView.tintColor` (retained if native child pane glass is re-enabled).
    #[allow(dead_code)]
    pub fn pane_tint_color(&self) -> Rgba {
        if self.is_dark {
            with_alpha(mix(self.bg, self.pill, 0.26), 1.0)
        } else {
            with_alpha(mix(self.bg, hex(0xffffff), 0.15), 1.0)
        }
    }

    /// Interior theme wash (retained if native child pane glass is re-enabled).
    #[allow(dead_code)]
    pub fn pane_interior_tint(&self) -> Rgba {
        let m = current_material();
        let base = if self.is_dark {
            self.bg
        } else {
            mix(self.bg, hex(0xffffff), 0.20)
        };
        let a = match m.kind {
            MaterialKind::LiquidGlassClear => 0.56,
            _ => {
                if self.is_dark {
                    0.80
                } else {
                    0.78
                }
            }
        };
        with_alpha(base, a)
    }

    /// Single translucent theme wash layered over macOS's native glass material (outer window shell).
    pub fn window_bg(&self) -> Rgba {
        let m = current_material();
        if !m.is_glass() {
            return self.bg;
        }
        if crate::macos_app::has_native_pane_glass() {
            return TRANSPARENT;
        }
        self.shell_wash_color()
    }

    /// Floating inset content pane background.
    pub fn pane_bg(&self) -> Rgba {
        let m = current_material();
        if !m.is_glass() {
            return self.bg;
        }
        if crate::macos_app::has_native_pane_glass() {
            return TRANSPARENT;
        }
        let base = if self.is_dark {
            mix(self.bg, self.pill, 0.08)
        } else {
            mix(self.bg, hex(0xffffff), 0.25)
        };
        let a = match m.kind {
            MaterialKind::LiquidGlassClear => {
                if self.is_dark {
                    0.76
                } else {
                    0.78
                }
            }
            MaterialKind::FrostedGlass => {
                if self.is_dark {
                    0.92
                } else {
                    0.92
                }
            }
            _ => {
                if self.is_dark {
                    0.90
                } else {
                    0.90
                }
            }
        };
        with_alpha(base, a)
    }

    /// Crisp 1pt dark outer hairline groove immediately outside the bright glass bevel rim.
    pub fn pane_outer_groove(&self) -> Rgba {
        if !current_material().is_glass() {
            return TRANSPARENT;
        }
        if self.is_dark {
            with_alpha(hex(0x000000), 0.54)
        } else {
            with_alpha(hex(0x000000), 0.08)
        }
    }

    /// 1pt vertical side rim color (immediately inside the dark outer groove).
    pub fn pane_border(&self) -> Rgba {
        let m = current_material();
        if !m.is_glass() {
            return self.border;
        }
        if self.is_dark {
            with_alpha(mix(hex(0xffffff), self.text, 0.45), 0.082)
        } else {
            with_alpha(hex(0xffffff), 0.65)
        }
    }

    /// 1pt top/bottom specular rim color (paired symmetrically on top & bottom continuous shoulders).
    pub fn pane_top_highlight(&self) -> Rgba {
        if self.is_dark {
            with_alpha(mix(hex(0xffffff), self.text, 0.45), 0.165)
        } else {
            with_alpha(hex(0xffffff), 0.96)
        }
    }

    /// Calibrated 8pt symmetric top + bottom optical glass inner bevel glow intensity.
    pub fn pane_top_sheen(&self) -> Option<Rgba> {
        if !current_material().is_glass() || crate::macos_app::has_native_pane_glass() {
            return None;
        }
        if self.is_dark {
            Some(with_alpha(mix(hex(0xffffff), self.text, 0.45), 0.072))
        } else {
            Some(with_alpha(hex(0xffffff), 0.78))
        }
    }

    /// Strictly downward subtle grounding shadow under floating glass panes (zero upward halo above the pane).
    pub fn pane_drop_shadow(&self) -> Vec<gpui::BoxShadow> {
        let m = current_material();
        if !m.is_glass() || crate::macos_app::has_native_pane_glass() {
            return Vec::new();
        }
        if self.is_dark {
            vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.24),
                offset: gpui::point(gpui::px(0.0), gpui::px(2.0)),
                blur_radius: gpui::px(5.0),
                spread_radius: gpui::px(0.0),
                inset: false,
            }]
        } else {
            vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.06),
                offset: gpui::point(gpui::px(0.0), gpui::px(1.5)),
                blur_radius: gpui::px(5.0),
                spread_radius: gpui::px(0.0),
                inset: false,
            }]
        }
    }

    /// Crisp 1px top rim color for the single continuous gradient stroke on lifted selected rows.
    pub fn row_top_highlight(&self) -> Rgba {
        if self.is_dark {
            with_alpha(hex(0xffffff), 0.21)
        } else {
            with_alpha(hex(0x000000), 0.065)
        }
    }

    /// Gentle outer lift shadow for continuous-squircle selected row cards.
    #[allow(dead_code)]
    pub fn row_selected_drop_shadow(&self) -> Vec<gpui::BoxShadow> {
        let m = current_material();
        if !m.is_glass() {
            return Vec::new();
        }
        if self.is_dark {
            vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.20),
                offset: gpui::point(gpui::px(0.0), gpui::px(1.5)),
                blur_radius: gpui::px(4.5),
                spread_radius: gpui::px(0.0),
                inset: false,
            }]
        } else {
            vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.065),
                offset: gpui::point(gpui::px(0.0), gpui::px(1.0)),
                blur_radius: gpui::px(3.5),
                spread_radius: gpui::px(0.0),
                inset: false,
            }]
        }
    }

    /// Directional specular top catch-light + soft grounding shadow under floating glass panes.
    #[allow(dead_code)]
    pub fn pane_shadow(&self) -> Vec<gpui::BoxShadow> {
        let m = current_material();
        if !m.is_glass() {
            return Vec::new();
        }
        if self.is_dark {
            vec![
                gpui::BoxShadow {
                    color: gpui::hsla(0.0, 0.0, 1.0, 0.22),
                    offset: gpui::point(gpui::px(0.0), gpui::px(1.0)),
                    blur_radius: gpui::px(0.0),
                    spread_radius: gpui::px(0.0),
                    inset: true,
                },
                gpui::BoxShadow {
                    color: gpui::hsla(0.0, 0.0, 0.0, 0.36),
                    offset: gpui::point(gpui::px(0.0), gpui::px(3.0)),
                    blur_radius: gpui::px(12.0),
                    spread_radius: gpui::px(0.0),
                    inset: false,
                },
            ]
        } else {
            vec![
                gpui::BoxShadow {
                    color: gpui::hsla(0.0, 0.0, 1.0, 0.95),
                    offset: gpui::point(gpui::px(0.0), gpui::px(1.0)),
                    blur_radius: gpui::px(0.0),
                    spread_radius: gpui::px(0.0),
                    inset: true,
                },
                gpui::BoxShadow {
                    color: gpui::hsla(0.0, 0.0, 0.0, 0.07),
                    offset: gpui::point(gpui::px(0.0), gpui::px(2.0)),
                    blur_radius: gpui::px(8.0),
                    spread_radius: gpui::px(0.0),
                    inset: false,
                },
            ]
        }
    }

    /// Recessed glass well for capsule segmented controls & search pill sitting in the outer glass shell.
    pub fn chrome_surface(&self) -> Rgba {
        let m = current_material();
        if !m.is_glass() {
            return self.surface;
        }
        if self.is_dark {
            with_alpha(mix(self.text, self.pill, 0.35), 0.08)
        } else {
            with_alpha(self.text, 0.055)
        }
    }

    /// Raised active segment fill inside capsule glass pickers (`All / Mine / Reviews`, `Split / Unified`).
    pub fn pill_active_bg(&self) -> Rgba {
        let m = current_material();
        if !m.is_glass() {
            return self.surface_alt;
        }
        if self.is_dark {
            with_alpha(mix(self.pill, self.text, 0.28), 0.42)
        } else {
            with_alpha(mix(self.bg, hex(0xffffff), 0.75), 0.96)
        }
    }

    /// Shared raised glass surface for utility buttons (`Open`, neutral `Squash and merge`, etc.).
    pub fn control_bg(&self) -> Rgba {
        let m = current_material();
        if !m.is_glass() {
            return self.surface_alt;
        }
        if self.is_dark {
            with_alpha(mix(self.pill, self.text, 0.22), 0.30)
        } else {
            with_alpha(mix(self.bg, hex(0xffffff), 0.65), 0.88)
        }
    }

    /// Directional gradient fill for lifted selected rows (theme-harmonized brighter top -> softer bottom).
    pub fn row_selected_fill(&self) -> gpui::Background {
        let m = current_material();
        if !m.is_glass() {
            return self.row_selected.into();
        }
        if self.is_dark {
            let base = mix(self.pill, self.text, 0.22);
            let top = with_alpha(base, 0.36);
            let bot = with_alpha(base, 0.22);
            gpui::linear_gradient(
                180.0,
                gpui::linear_color_stop(top, 0.0),
                gpui::linear_color_stop(bot, 1.0),
            )
        } else {
            let top = with_alpha(mix(self.bg, hex(0xffffff), 0.80), 1.0);
            let bot = with_alpha(mix(self.bg, hex(0xf8f9fb), 0.65), 0.92);
            gpui::linear_gradient(
                180.0,
                gpui::linear_color_stop(top, 0.0),
                gpui::linear_color_stop(bot, 1.0),
            )
        }
    }

    /// Whisper-soft hairline border on the active selected row (top catch-light + shadow provide the lift).
    pub fn row_selected_border(&self) -> Rgba {
        if self.is_dark {
            with_alpha(self.text, 0.08)
        } else {
            with_alpha(self.text, 0.06)
        }
    }

    /// Gentle outer lift shadow on the active selected row card (continuous squircle handles the top rim).
    pub fn row_selected_shadow(&self) -> Vec<gpui::BoxShadow> {
        let m = current_material();
        if !m.is_glass() {
            return Vec::new();
        }
        if self.is_dark {
            vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.26),
                offset: gpui::point(gpui::px(0.0), gpui::px(2.0)),
                blur_radius: gpui::px(5.0),
                spread_radius: gpui::px(0.0),
                inset: false,
            }]
        } else {
            vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.08),
                offset: gpui::point(gpui::px(0.0), gpui::px(1.5)),
                blur_radius: gpui::px(4.0),
                spread_radius: gpui::px(0.0),
                inset: false,
            }]
        }
    }

    /// Subtle lift shadow for active segmented pill (continuous squircle handles the specular rim — no circular double-outline).
    pub fn pill_shadow(&self) -> Vec<gpui::BoxShadow> {
        let m = current_material();
        if !m.is_glass() {
            return Vec::new();
        }
        if self.is_dark {
            vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.22),
                offset: gpui::point(gpui::px(0.0), gpui::px(1.5)),
                blur_radius: gpui::px(3.0),
                spread_radius: gpui::px(0.0),
                inset: false,
            }]
        } else {
            vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.08),
                offset: gpui::point(gpui::px(0.0), gpui::px(1.0)),
                blur_radius: gpui::px(2.5),
                spread_radius: gpui::px(0.0),
                inset: false,
            }]
        }
    }

    /// Apple Liquid Glass tinted primary action pill (directional sheen + specular rim + lift shadow).
    pub fn glass_tinted_pill(&self, base: Rgba) -> GlassPillStyle {
        let is_glass = current_material().is_glass();
        let top_a = if is_glass { 0.84 } else { 1.0 };
        let bot_a = if is_glass { 0.94 } else { 1.0 };
        let top = with_alpha(mix(base, hex(0xffffff), 0.16), top_a);
        let bot = with_alpha(mix(base, hex(0x000000), 0.14), bot_a);
        let fill = gpui::linear_gradient(
            180.0,
            gpui::linear_color_stop(top, 0.0),
            gpui::linear_color_stop(bot, 1.0),
        );
        let lift = |c: Rgba| with_alpha(mix(c, hex(0xffffff), 0.10), c.a);
        let hover_fill = gpui::linear_gradient(
            180.0,
            gpui::linear_color_stop(lift(top), 0.0),
            gpui::linear_color_stop(lift(bot), 1.0),
        );
        let border = with_alpha(
            mix(hex(0xffffff), base, 0.25),
            if self.is_dark { 0.34 } else { 0.28 },
        );
        let shadow = vec![
            gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 1.0, if self.is_dark { 0.28 } else { 0.38 }),
                offset: gpui::point(gpui::px(0.0), gpui::px(1.0)),
                blur_radius: gpui::px(0.0),
                spread_radius: gpui::px(0.0),
                inset: true,
            },
            gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, if self.is_dark { 0.22 } else { 0.10 }),
                offset: gpui::point(gpui::px(0.0), gpui::px(1.0)),
                blur_radius: gpui::px(2.5),
                spread_radius: gpui::px(0.0),
                inset: false,
            },
        ];
        GlassPillStyle {
            fill,
            hover_fill,
            border,
            fg: hex(0xffffff),
            shadow,
        }
    }

    pub fn glass_green_pill(&self) -> GlassPillStyle {
        // Rich translucent emerald calibrated with theme green (never flat olive pastel)
        let base = mix(hex(0x289948), self.green, 0.30);
        self.glass_tinted_pill(base)
    }

    pub fn glass_red_pill(&self) -> GlassPillStyle {
        let base = mix(hex(0xc9383a), self.red, 0.35);
        self.glass_tinted_pill(base)
    }

    pub fn glass_amber_pill(&self) -> GlassPillStyle {
        let base = mix(hex(0xc47b24), self.amber, 0.35);
        self.glass_tinted_pill(base)
    }

    /// Theme-adaptive primary Liquid Glass capsule pill tinted with the active theme's `accent`,
    /// automatically choosing dark or light ink text for contrast across all 34 themes.
    pub fn glass_accent_pill(&self) -> GlassPillStyle {
        let mut style = self.glass_tinted_pill(self.accent);
        let lum = 0.2126 * self.accent.r + 0.7152 * self.accent.g + 0.0722 * self.accent.b;
        if lum > 0.54 {
            style.fg = mix(self.bg, hex(0x000000), 0.35);
        }
        style
    }

    /// Short-throw modal elevation + top glass catch-light.
    pub fn modal_shadow(&self) -> Vec<gpui::BoxShadow> {
        let (a_main, a_tight, a_rim) = if self.is_dark {
            (0.30, 0.22, 0.22)
        } else {
            (0.11, 0.07, 0.95)
        };
        vec![
            gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 1.0, a_rim),
                offset: gpui::point(gpui::px(0.0), gpui::px(1.0)),
                blur_radius: gpui::px(0.0),
                spread_radius: gpui::px(0.0),
                inset: true,
            },
            gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, a_main),
                offset: gpui::point(gpui::px(0.0), gpui::px(8.0)),
                blur_radius: gpui::px(28.0),
                spread_radius: gpui::px(0.0),
                inset: false,
            },
            gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, a_tight),
                offset: gpui::point(gpui::px(0.0), gpui::px(1.0)),
                blur_radius: gpui::px(2.5),
                spread_radius: gpui::px(0.0),
                inset: false,
            },
        ]
    }

    /// Subtle glass-etched keycap fill & hairline border for refined Apple-style shortcut hints.
    pub fn keycap_fill(&self) -> Rgba {
        let m = current_material();
        if !m.is_glass() {
            return self.keycap_bg;
        }
        if self.is_dark {
            with_alpha(hex(0xffffff), 0.055)
        } else {
            with_alpha(hex(0xffffff), 0.62)
        }
    }

    pub fn keycap_border(&self) -> Rgba {
        if self.is_dark {
            with_alpha(hex(0xffffff), 0.11)
        } else {
            with_alpha(hex(0x000000), 0.10)
        }
    }

    pub fn keycap_shadow(&self) -> Vec<gpui::BoxShadow> {
        if self.is_dark {
            vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.25),
                offset: gpui::point(gpui::px(0.0), gpui::px(0.75)),
                blur_radius: gpui::px(0.5),
                spread_radius: gpui::px(0.0),
                inset: false,
            }]
        } else {
            vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.07),
                offset: gpui::point(gpui::px(0.0), gpui::px(0.75)),
                blur_radius: gpui::px(0.5),
                spread_radius: gpui::px(0.0),
                inset: false,
            }]
        }
    }

    /// Soft glass hover wash.
    pub fn row_hover_bg(&self) -> Rgba {
        self.surface_hover
    }

    /// Footer sits directly in the airy glass shell with zero seam.
    pub fn footer_bg(&self) -> Rgba {
        let m = current_material();
        if !m.is_glass() {
            return self.surface;
        }
        TRANSPARENT
    }

    /// Diff canvas sits directly inside the floating glass pane (no redundant double wash).
    pub fn diff_bg(&self) -> Rgba {
        let m = current_material();
        if !m.is_glass() {
            return self.bg;
        }
        TRANSPARENT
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
    // Harmonize raw GitHub label colors softly toward the active palette so labels never clash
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
    fn test_all_34_themes_present_and_unique() {
        assert_eq!(THEMES.len(), 34);
        let dark_count = THEMES.iter().filter(|t| t.is_dark).count();
        let light_count = THEMES.iter().filter(|t| !t.is_dark).count();
        assert_eq!(dark_count, 21);
        assert_eq!(light_count, 13);

        let mut ids = std::collections::HashSet::new();
        for spec in THEMES {
            assert!(ids.insert(spec.id), "duplicate theme id: {}", spec.id);
            let t = Theme::from_spec(spec);
            assert_eq!(t.name, spec.name);
        }
        assert_eq!(find_theme_spec("cinder peak").unwrap().id, "cinder-peak");
        assert_eq!(find_theme_spec("merino light").unwrap().id, "merino-light");
        assert_eq!(find_theme_spec("Whitby Bay").unwrap().id, "whitby-bay");
        assert_eq!(
            find_theme_spec("Terracotta Noon").unwrap().id,
            "terracotta-noon"
        );
    }
}
