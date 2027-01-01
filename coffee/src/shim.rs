//! The GPUI names `gpui/src/theme.rs` uses, over Coffee's types, so both apps share one theme file.

use coffee::{Color, Gradient};

pub type Rgba = Color;
pub type Pixels = f32;

pub const fn px(v: f32) -> Pixels {
    v
}

pub fn point(x: f32, y: f32) -> coffee::Point {
    coffee::pt(x, y)
}

/// The theme only uses greys, so hue and saturation are ignored.
pub fn hsla(_h: f32, _s: f32, l: f32, a: f32) -> Color {
    Color {
        r: l,
        g: l,
        b: l,
        a,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BoxShadow {
    pub color: Color,
    pub offset: coffee::Point,
    pub blur_radius: f32,
    pub spread_radius: f32,
    pub inset: bool,
}

#[derive(Clone)]
pub enum Background {
    Solid(Color),
    Gradient(Gradient),
}

impl From<Color> for Background {
    fn from(c: Color) -> Self {
        Self::Solid(c)
    }
}

pub fn linear_color_stop(c: Color, at: f32) -> (f32, Color) {
    (at, c)
}

pub fn linear_gradient(angle: f32, a: (f32, Color), b: (f32, Color)) -> Background {
    Background::Gradient(Gradient::linear(angle, &[a, b]))
}
