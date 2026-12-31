//! Decodes images into Coffee `Pixels`. Finding and downloading them is in `sup_core::images`.

use anyhow::{Result, anyhow};
use coffee::Pixels;
use objc2::AnyThread;
use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSGraphicsContext, NSImage};
use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
    CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSData, NSSize};
use objc2_image_io::{
    CGImageSource, kCGImagePropertyPixelHeight, kCGImagePropertyPixelWidth,
    kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform,
    kCGImageSourceThumbnailMaxPixelSize,
};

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

/// A `w` by `h` picture of whatever `draw` puts in the context.
fn paint(w: u32, h: u32, draw: impl FnOnce(&CGContext)) -> Result<Vec<u8>> {
    let mut bgra = vec![0u8; w as usize * h as usize * 4];
    // SAFETY: the buffer is `h` rows of `w * 4` bytes and outlives the context.
    let ctx = unsafe {
        CGBitmapContextCreate(
            bgra.as_mut_ptr().cast(),
            w as usize,
            h as usize,
            8,
            w as usize * 4,
            CGColorSpace::with_name(Some(kCGColorSpaceSRGB)).as_deref(),
            CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
        )
    };
    let ctx = ctx.ok_or_else(|| anyhow!("no room for a {w}x{h} image"))?;
    // Smoothing thickens text for old screens.
    CGContext::set_allows_font_smoothing(Some(&ctx), false);
    draw(&ctx);
    drop(ctx);
    Ok(bgra)
}

fn rect(w: u32, h: u32) -> CGRect {
    CGRect::new(CGPoint::ZERO, CGSize::new(w as f64, h as f64))
}

type Attrs<'a> = Vec<(&'a str, std::borrow::Cow<'a, str>)>;

/// The attributes of a tag, given what follows its name.
fn attrs(mut tag: &str) -> Attrs<'_> {
    let mut out = Vec::new();
    while let Some((name, rest)) = tag.split_once('=') {
        let rest = rest.trim_start();
        let Some(quote) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            break;
        };
        let Some((value, rest)) = rest[1..].split_once(quote) else {
            break;
        };
        out.push((name.trim(), value.into()));
        tag = rest;
    }
    out
}

fn length(attrs: &Attrs, name: &str, em: f32) -> Option<f32> {
    let v = attrs.iter().find(|(k, _)| *k == name)?.1.trim();
    match v.strip_suffix("em") {
        Some(v) => v.parse::<f32>().ok().map(|v| v * em),
        None => v.trim_end_matches("px").parse().ok(),
    }
}

fn set<'a>(attrs: &mut Attrs<'a>, name: &'a str, value: std::borrow::Cow<'a, str>) {
    attrs.retain(|(k, _)| *k != name);
    attrs.push((name, value));
}

fn open_text(out: &mut String, attrs: &Attrs) {
    out.push_str("<text");
    let faded = attrs.iter().any(|(k, _)| *k == "opacity");
    for (k, v) in attrs {
        let k = if *k == "fill-opacity" && !faded {
            "opacity"
        } else {
            k
        };
        let q = if v.contains('"') { '\'' } else { '"' };
        out.extend([" ", k, "="]);
        out.push(q);
        out.push_str(v);
        out.push(q);
    }
    out.push('>');
}

/// macOS ignores where a `tspan` says it goes, and `fill-opacity` on text. GitHub's own badges use
/// both, so each placed `tspan` becomes a `text`, faded with `opacity`. It also tries only the first
/// font of a list, and badges start with one Macs don't have.
fn place_text(svg: &str) -> String {
    let svg = &svg
        .replace("&#39;DejaVu Sans&#39;,", "")
        .replace("DejaVu Sans,", "");
    let mut out = String::with_capacity(svg.len() + 256);
    let mut rest = svg.as_str();
    // The open `text`, the line it is on, and for each open `tspan` whether it was placed.
    let mut text: Option<(Attrs, f32)> = None;
    let mut spans: Vec<bool> = Vec::new();
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find('>') else { break };
        let (tag, after) = rest.split_at(end + 1);
        rest = after;
        let body = tag[1..end].trim_end_matches('/');
        let (name, list) = body
            .split_once(|c: char| c.is_ascii_whitespace())
            .unwrap_or((body, ""));
        let empty = tag.ends_with("/>");
        match (name, &mut text) {
            ("text", None) if !empty => {
                let list = attrs(list);
                open_text(&mut out, &list);
                let y = length(&list, "y", 16.0).unwrap_or(0.0);
                text = Some((list, y));
                spans.clear();
            }
            ("/text", Some(_)) => {
                out.push_str(tag);
                text = None;
            }
            ("tspan", Some((base, line))) if !empty => {
                let own = attrs(list);
                let placed = own.iter().any(|(k, _)| matches!(*k, "x" | "y" | "dy"));
                spans.push(placed);
                if !placed {
                    out.push_str(tag);
                    continue;
                }
                let em = length(&own, "font-size", 16.0)
                    .or_else(|| length(base, "font-size", 16.0))
                    .unwrap_or(16.0);
                *line =
                    length(&own, "y", em).unwrap_or(*line) + length(&own, "dy", em).unwrap_or(0.0);
                let mut all = base.clone();
                for (k, v) in own {
                    set(&mut all, k, v);
                }
                all.retain(|(k, _)| *k != "dy");
                set(&mut all, "y", line.to_string().into());
                out.push_str("</text>");
                open_text(&mut out, &all);
            }
            ("/tspan", Some((base, _))) => {
                if spans.pop() == Some(true) {
                    out.push_str("</text>");
                    open_text(&mut out, base);
                } else {
                    out.push_str(tag);
                }
            }
            _ => out.push_str(tag),
        }
    }
    out.push_str(rest);
    out
}

fn paint_svg(bytes: &[u8]) -> Result<(u32, u32, f32, Vec<u8>, NSSize)> {
    let svg = place_text(&String::from_utf8_lossy(bytes));
    let img = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(svg.as_bytes()))
        .ok_or_else(|| anyhow!("svg parse failed"))?;
    let size = img.size();
    let (nw, nh) = (size.width.max(1.0) as f32, size.height.max(1.0) as f32);
    let max = MAX_DECODE_DIM as f32;
    let scale = (max / nw).min(max / nh).min(2.0);
    let (w, h) = (
        (nw * scale).round().max(1.0) as u32,
        (nh * scale).round().max(1.0) as u32,
    );
    let bgra = paint(w, h, |ctx| {
        let gc = NSGraphicsContext::graphicsContextWithCGContext_flipped(ctx, false);
        NSGraphicsContext::setCurrentContext(Some(&gc));
        img.drawInRect(rect(w, h));
        NSGraphicsContext::setCurrentContext(None);
    })?;
    Ok((w, h, scale, bgra, size))
}

/// The first frame, upright, with its long side at most `MAX_DECODE_DIM`, and its full size.
fn read(bytes: &[u8]) -> Option<(CFRetained<CGImage>, f32)> {
    let data = CFData::from_bytes(bytes);
    // SAFETY: the options are the types ImageIO documents for these keys.
    unsafe {
        let src = CGImageSource::with_data(&data, None)?;
        let props = src.properties_at_index(0, None)?;
        let props = props.cast_unchecked::<CFString, CFType>();
        let side = |k| props.get(k)?.downcast_ref::<CFNumber>()?.as_i64();
        let long = side(kCGImagePropertyPixelWidth)?.max(side(kCGImagePropertyPixelHeight)?);
        let (yes, max) = (
            CFBoolean::new(true),
            CFNumber::new_i64(MAX_DECODE_DIM as i64),
        );
        let opts = CFDictionary::<CFString, CFType>::from_slices(
            &[
                kCGImageSourceCreateThumbnailFromImageAlways,
                kCGImageSourceCreateThumbnailWithTransform,
                kCGImageSourceThumbnailMaxPixelSize,
            ],
            &[yes.as_ref(), yes.as_ref(), max.as_ref()],
        );
        let img = src.thumbnail_at_index(0, Some(opts.as_opaque()))?;
        Some((img, long as f32))
    }
}

/// Pixels and the scale from full size, as BGRA.
pub fn decode_raw(bytes: &[u8]) -> Result<(u32, u32, f32, Vec<u8>)> {
    let (img, long) = read(bytes).ok_or_else(|| anyhow!("image decode failed"))?;
    let (w, h) = (
        CGImage::width(Some(&img)) as u32,
        CGImage::height(Some(&img)) as u32,
    );
    let bgra = paint(w, h, |ctx| {
        CGContext::draw_image(Some(ctx), rect(w, h), Some(&img))
    })?;
    Ok((w, h, w.max(h) as f32 / long, bgra))
}

pub fn decode(bytes: &[u8]) -> Result<Picture> {
    // Workers have no run loop to empty a pool for them.
    autoreleasepool(|_| {
        if is_svg(bytes) {
            let (w, h, scale, bgra, size) = paint_svg(bytes)?;
            return Ok(Picture {
                bytes: bgra.len(),
                pixels: Pixels::new(w, h, scale, bgra),
                w: size.width as f32,
                h: size.height as f32,
            });
        }
        let (w, h, scale, bgra) = decode_raw(bytes)?;
        Ok(Picture {
            bytes: bgra.len(),
            pixels: Pixels::new(w, h, scale, bgra),
            w: w as f32 / scale,
            h: h as f32 / scale,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="40">{body}</svg>"#)
    }

    /// The rows of the picture, in points, that hold any ink.
    fn ink(body: &str) -> Vec<u32> {
        let p = paint_svg(svg(body).as_bytes()).unwrap();
        (0..40)
            .filter(|y| {
                p.3[(y * 2 * 120 * 4) as usize..][..120 * 8]
                    .iter()
                    .any(|b| *b > 0)
            })
            .collect()
    }

    #[test]
    fn a_placed_tspan_is_where_it_says() {
        let plain = ink(r#"<text x="5" y="30" font-size="11">HH</text>"#);
        assert!(plain[0] > 15 && plain.last() < Some(&32), "{plain:?}");
        let placed = ink(r#"<text font-size="11"><tspan x="5" y="30">HH</tspan></text>"#);
        assert_eq!(placed, plain);
        let lines = ink(
            r#"<text y="10" font-size="10"><tspan x="5">HH</tspan><tspan x="5" dy="2em">HH</tspan></text>"#,
        );
        assert!(lines.contains(&5) && lines.contains(&25) && !lines.contains(&14));
    }

    #[test]
    fn odd_markup_comes_through_unchanged() {
        for s in [
            "",
            "<",
            "<text",
            "a<!-- > <tspan x='1'> -->b",
            "</tspan></text>",
            "<text x=1>é</text",
            "<tspan x='1'/>",
        ] {
            place_text(s);
        }
        let s = svg("<!-- a > b --><path d='M0 0'/><title>text</title>");
        assert_eq!(place_text(&s), s);
    }

    #[test]
    fn a_picture_keeps_its_size_and_colour_and_junk_fails() {
        let png = include_bytes!("../../core/testdata/images/stats.png");
        let (w, h, scale, px) = decode_raw(png).unwrap();
        assert_eq!((w, h, scale), (1200, 760, 1.0));
        assert_eq!(px.len(), 1200 * 760 * 4);
        assert!(decode(b"garbage").is_err());
        assert!(decode(b"<svg").is_err());
    }
}
