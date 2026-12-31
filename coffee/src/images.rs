//! Decodes images into Coffee `Pixels`. Finding and downloading them is in `sup_core::images`.

use std::sync::{Arc, OnceLock};

use anyhow::{Result, anyhow, bail};
use coffee::Pixels;

pub use sup_core::images::*;

#[derive(Clone)]
pub struct Picture {
    pub pixels: Pixels,
    /// Natural size in points.
    pub w: f32,
    pub h: f32,
    pub bytes: usize,
}

pub enum ImageState {
    Loading,
    Ready(Picture),
    Failed(String),
}

const MAX_DECODE_DIM: u32 = 1280;

pub fn load_picture(key: &str, download_url: &str) -> Result<Picture> {
    load_image(key, download_url, decode)
}

fn is_svg(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    let head = head.trim_start_matches('\u{feff}').trim_start();
    head.starts_with("<svg") || (head.starts_with("<?xml") && head.contains("<svg"))
}

fn svg_fonts() -> Arc<resvg::usvg::fontdb::Database> {
    static DB: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = resvg::usvg::fontdb::Database::new();
        for path in [
            "/System/Library/Fonts/Helvetica.ttc",
            "/System/Library/Fonts/SFNS.ttf",
            "/System/Library/Fonts/SFNSMono.ttf",
            "/System/Library/Fonts/Supplemental/Verdana.ttf",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
        ] {
            if let Ok(data) = std::fs::read(path) {
                db.load_font_data(data);
            }
        }
        db.set_sans_serif_family("Helvetica");
        db.set_monospace_family("SF Mono");
        Arc::new(db)
    })
    .clone()
}

fn decode_svg(bytes: &[u8]) -> Result<Picture> {
    use resvg::{tiny_skia, usvg};
    let mut opt = usvg::Options::default();
    if bytes.windows(5).any(|w| w.eq_ignore_ascii_case(b"<text")) {
        opt.fontdb = svg_fonts();
    }
    let tree = usvg::Tree::from_data(bytes, &opt).map_err(|e| anyhow!("svg parse failed: {e}"))?;
    let (nw, nh) = (tree.size().width().max(1.0), tree.size().height().max(1.0));
    let max = MAX_DECODE_DIM as f32;
    let scale = (max / nw).min(max / nh).min(2.0);
    let (w, h) = (
        (nw * scale).round().max(1.0) as u32,
        (nh * scale).round().max(1.0) as u32,
    );
    let mut map = tiny_skia::Pixmap::new(w, h).ok_or_else(|| anyhow!("svg too large"))?;
    let fit = tiny_skia::Transform::from_scale(w as f32 / nw, h as f32 / nh);
    resvg::render(&tree, fit, &mut map.as_mut());
    // Already premultiplied, as Coffee wants; only the channel order differs.
    let mut bgra = map.take();
    bgra.as_chunks_mut::<4>()
        .0
        .iter_mut()
        .for_each(|p| p.swap(0, 2));
    Ok(Picture {
        bytes: bgra.len(),
        pixels: Pixels::new(w, h, scale, bgra),
        w: nw,
        h: nh,
    })
}

pub fn decode(bytes: &[u8]) -> Result<Picture> {
    if is_svg(bytes) {
        return decode_svg(bytes);
    }
    let img = image::load_from_memory(bytes).map_err(|e| anyhow!("image decode failed: {e}"))?;
    let (nw, nh) = (img.width(), img.height());
    if nw == 0 || nh == 0 {
        bail!("empty image");
    }
    let img = if nw.max(nh) > MAX_DECODE_DIM {
        img.resize(
            MAX_DECODE_DIM,
            MAX_DECODE_DIM,
            image::imageops::FilterType::Triangle,
        )
    } else {
        img
    };
    let mut px = img.into_rgba8();
    for p in px.as_chunks_mut::<4>().0 {
        let a = p[3] as u16;
        let mul = |c: u8| ((c as u16 * a + 127) / 255) as u8;
        *p = [mul(p[2]), mul(p[1]), mul(p[0]), p[3]];
    }
    let (w, h) = px.dimensions();
    let bytes = px.len();
    let pixels = Pixels::new(w, h, w as f32 / nw as f32, px.into_raw());
    Ok(Picture {
        bytes,
        pixels,
        w: nw as f32,
        h: nh as f32,
    })
}
