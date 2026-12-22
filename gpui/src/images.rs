//! Decodes images into GPUI `RenderImage`s. Extraction and disk caching are in `sup_core::images`.

use std::sync::{Arc, OnceLock};

use anyhow::{Result, anyhow, bail};
use gpui::RenderImage;
use image::Frame;
use smallvec::SmallVec;

pub use sup_core::images::*;

use crate::model::PrDetail;

#[derive(Clone)]
pub struct LoadedImage {
    pub render: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
    /// Pixel density scale (`2.0` for 2x-rasterized SVGs, `1.0` for raster images).
    pub scale: f32,
    /// Uncompressed decoded BGRA byte size (used for LRU cache byte budgeting).
    pub pixel_bytes: usize,
}

#[derive(Clone)]
pub enum ImageEntry {
    Loading,
    Ready(LoadedImage),
    Failed(String),
}

/// Collects every image in `detail`, picking dark or light variants to match the current theme.
pub fn collect_detail_images(detail: &PrDetail) -> Vec<ImageJob> {
    sup_core::images::collect_detail_images(detail, crate::theme::current_theme().is_dark)
}

/// Loads an image from the demo set, the disk cache or the network as a BGRA `RenderImage`.
pub fn load_render_image(key: &str, download_url: &str) -> Result<LoadedImage> {
    load_image(key, download_url, decode_to_render_image)
}

fn is_svg_bytes(bytes: &[u8]) -> bool {
    let head_len = bytes.len().min(512);
    let Ok(head) = std::str::from_utf8(&bytes[..head_len]) else {
        return false;
    };
    let t = head.trim_start_matches('\u{feff}').trim_start();
    t.starts_with("<svg")
        || t.starts_with("<SVG")
        || (t.starts_with("<?xml") && (t.contains("<svg") || t.contains("<SVG")))
}

const MAX_DECODE_DIM: u32 = 1280;

fn empty_fontdb() -> &'static Arc<resvg::usvg::fontdb::Database> {
    static EMPTY: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    EMPTY.get_or_init(|| Arc::new(resvg::usvg::fontdb::Database::new()))
}

fn svg_fontdb() -> &'static Arc<resvg::usvg::fontdb::Database> {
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
            if std::path::Path::new(path).exists() {
                let _ = db.load_font_file(path);
            }
        }
        db.set_sans_serif_family("Helvetica");
        db.set_monospace_family("SF Mono");
        Arc::new(db)
    })
}

fn svg_has_text(bytes: &[u8]) -> bool {
    bytes.windows(5).any(|w| w.eq_ignore_ascii_case(b"<text"))
}

fn decode_svg_to_render_image(bytes: &[u8]) -> Result<LoadedImage> {
    let fontdb = if svg_has_text(bytes) {
        svg_fontdb().clone()
    } else {
        empty_fontdb().clone()
    };
    let opt = resvg::usvg::Options {
        fontdb,
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_data(bytes, &opt)
        .map_err(|e| anyhow!("svg parse failed: {e}"))?;
    let sz = tree.size();
    let nat_w = sz.width().max(1.0);
    let nat_h = sz.height().max(1.0);
    // Uniform scale factor preserves exact aspect ratio even when clamping large SVGs.
    let max_dim = MAX_DECODE_DIM as f32;
    let scale = (max_dim / nat_w).min(max_dim / nat_h).min(2.0);
    let w = (nat_w * scale).round().max(1.0) as u32;
    let h = (nat_h * scale).round().max(1.0) as u32;
    let sx = w as f32 / nat_w;
    let sy = h as f32 / nat_h;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)
        .ok_or_else(|| anyhow!("svg pixmap allocation failed"))?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(sx, sy),
        &mut pixmap.as_mut(),
    );
    // tiny_skia outputs premultiplied RGBA; convert to straight BGRA for GPUI's Metal atlas.
    let mut bgra = pixmap.take();
    for px in bgra.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else if a < 255 {
            let a16 = a as u16;
            let r = ((px[0] as u16 * 255 + a16 / 2) / a16).min(255) as u8;
            let g = ((px[1] as u16 * 255 + a16 / 2) / a16).min(255) as u8;
            let b = ((px[2] as u16 * 255 + a16 / 2) / a16).min(255) as u8;
            px[0] = b;
            px[1] = g;
            px[2] = r;
        } else {
            px.swap(0, 2);
        }
    }
    let pixel_bytes = bgra.len();
    let img = image::RgbaImage::from_raw(w, h, bgra)
        .ok_or_else(|| anyhow!("svg bgra buffer mismatch"))?;
    let frames = SmallVec::from_elem(Frame::new(img), 1);
    Ok(LoadedImage {
        render: Arc::new(RenderImage::new(frames)),
        width: w,
        height: h,
        scale: sx,
        pixel_bytes,
    })
}

pub fn decode_to_render_image(bytes: &[u8]) -> Result<LoadedImage> {
    if is_svg_bytes(bytes) {
        return decode_svg_to_render_image(bytes);
    }
    let img = image::load_from_memory(bytes).map_err(|e| anyhow!("image decode failed: {e}"))?;
    let orig_w = img.width();
    let orig_h = img.height();
    if orig_w == 0 || orig_h == 0 {
        bail!("empty image");
    }
    let mut rgba = if orig_w > MAX_DECODE_DIM || orig_h > MAX_DECODE_DIM {
        let resized = img.resize(
            MAX_DECODE_DIM,
            MAX_DECODE_DIM,
            image::imageops::FilterType::Triangle,
        );
        resized.into_rgba8()
    } else {
        img.into_rgba8()
    };
    let (dec_w, dec_h) = rgba.dimensions();
    let pixel_bytes = (dec_w as usize) * (dec_h as usize) * 4;
    // GPUI's Metal atlas expects BGRA pixels.
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let frames = SmallVec::from_elem(Frame::new(rgba), 1);
    Ok(LoadedImage {
        render: Arc::new(RenderImage::new(frames)),
        width: orig_w,
        height: orig_h,
        scale: 1.0,
        pixel_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decode_svg_badge_at_2x_retina() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 20 20"><rect width="20" height="20" fill="#ff9c7f" rx="2"/></svg>"##;
        let loaded = decode_to_render_image(svg).expect("svg should decode via resvg");
        assert_eq!(loaded.width, 40);
        assert_eq!(loaded.height, 40);
        assert!((loaded.scale - 2.0).abs() < 0.01);
    }

    #[test]
    fn test_decode_demo_image() {
        let loaded = load_render_image("demo:memory", "demo:memory").unwrap();
        assert!(loaded.width > 0 && loaded.height > 0);
    }

    #[test]
    fn test_svg_clamp_preserves_aspect_ratio() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="200"><rect width="1600" height="200" fill="red"/></svg>"#;
        let loaded = decode_to_render_image(svg).expect("wide svg decodes");
        assert_eq!(loaded.width, MAX_DECODE_DIM);
        assert_eq!(loaded.height, 160);
    }
}
