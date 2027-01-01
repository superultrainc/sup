//! Decodes images into Coffee `Pixels`. Finding and downloading them is in `sup_core::images`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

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
    CGImageSource, kCGImagePropertyAPNGLoopCount, kCGImagePropertyAPNGUnclampedDelayTime,
    kCGImagePropertyGIFDictionary, kCGImagePropertyGIFLoopCount,
    kCGImagePropertyGIFUnclampedDelayTime, kCGImagePropertyPNGDictionary,
    kCGImagePropertyPixelHeight, kCGImagePropertyPixelWidth, kCGImagePropertyWebPDictionary,
    kCGImagePropertyWebPLoopCount, kCGImagePropertyWebPUnclampedDelayTime,
    kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform,
    kCGImageSourceThumbnailMaxPixelSize,
};

pub use sup_core::images::*;
use sup_core::model::PrDetail;

#[derive(Clone)]
pub struct Picture {
    pub pixels: Pixels,
    /// Natural size in points.
    pub w: f32,
    pub h: f32,
    pub bytes: usize,
    /// The rest of a moving picture.
    pub reel: Option<Arc<Reel>>,
}

/// An image off the disk or the network.
pub enum Loaded {
    Picture(Picture),
    /// Only WebKit draws these as github.com does, and it wants the main thread.
    Svg(Vec<u8>),
}

pub enum ImageState {
    Loading,
    Ready(Picture),
    Failed(String),
}

const MAX_DECODE_DIM: u32 = 1280;

pub fn load_picture(key: &str, download_url: &str) -> Result<Loaded> {
    // A badge changes behind its address, so an old copy is only for when GitHub can't be reached.
    if download_url.contains("//camo.githubusercontent.com/") {
        let path = image_cache_path(key);
        let age = std::fs::metadata(&path).and_then(|m| m.modified());
        let old = age.is_ok_and(|t| t.elapsed().is_ok_and(|d| d.as_secs() > 600));
        if old
            && let Ok(bytes) = sup_core::github::download_image(download_url)
            && let Ok(loaded) = open(&bytes)
        {
            let _ = std::fs::write(&path, &bytes);
            return Ok(loaded);
        }
    }
    load_image(key, download_url, open)
}

fn open(bytes: &[u8]) -> Result<Loaded> {
    if !is_svg(bytes) {
        return decode(bytes).map(Loaded::Picture);
    }
    let drawn = std::fs::read(drawn_path(bytes)).map_err(anyhow::Error::from);
    match drawn.and_then(|d| from_drawn(&d)) {
        Ok(p) => Ok(Loaded::Picture(p)),
        Err(_) => Ok(Loaded::Svg(bytes.to_vec())),
    }
}

/// Where the PNG WebKit made of an SVG is kept, after its size and scale.
fn drawn_path(svg: &[u8]) -> std::path::PathBuf {
    let mut h = DefaultHasher::new();
    svg.hash(&mut h);
    image_cache_path(&format!("drawn:{:x}", h.finish()))
}

fn from_drawn(d: &[u8]) -> Result<Picture> {
    let (head, png) = d.split_at_checked(12).ok_or_else(|| anyhow!("cut off"))?;
    let n = |i: usize| f32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    let (w, h, scale) = (n(0), n(4), n(8));
    let (pw, ph, _, bgra) = decode_raw(png)?;
    Ok(Picture {
        bytes: bgra.len(),
        pixels: Pixels::new(pw, ph, scale, bgra),
        w,
        h,
        reel: None,
    })
}

/// The picture of an SVG WebKit has drawn, or macOS's own if it couldn't.
pub fn svg_picture(svg: &[u8], drawn: Result<crate::webkit::Drawn>) -> Result<Picture> {
    let Ok(d) = drawn else { return decode(svg) };
    let mut file = Vec::with_capacity(d.png.len() + 12);
    for n in [d.w, d.h, d.scale] {
        file.extend(n.to_le_bytes());
    }
    file.extend(&d.png);
    let picture = from_drawn(&file)?;
    let path = drawn_path(svg);
    let _ = path.parent().map(std::fs::create_dir_all);
    let _ = std::fs::write(path, file);
    Ok(picture)
}

/// Every picture in a PR's conversation, as GitHub's HTML has them.
pub fn detail_images(d: &PrDetail, dark: bool) -> Vec<ImageJob> {
    let mut out = Vec::new();
    let mut add = |text: &str, html: &str| out.extend(crate::html::doc(text, html).images(dark));
    add(&d.body, &d.body_html);
    d.comments
        .nodes
        .iter()
        .for_each(|c| add(&c.body, &c.body_html));
    d.reviews
        .nodes
        .iter()
        .for_each(|r| add(&r.body, &r.body_html));
    let threads = d.review_threads.nodes.iter();
    threads
        .flat_map(|t| &t.comments.nodes)
        .for_each(|c| add(&c.body, &c.body_html));
    out
}

/// One of GitHub's icons, white, from the path that draws it.
pub fn glyph(path: &str) -> Pixels {
    thread_local! {
        static MADE: RefCell<HashMap<String, Pixels>> = RefCell::new(HashMap::new());
    }
    if let Some(p) = MADE.with_borrow(|m| m.get(path).cloned()) {
        return p;
    }
    let safe: String = path.chars().filter(|c| !"<>\"&".contains(*c)).collect();
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="#fff" d="{safe}"/></svg>"##
    );
    let p =
        decode(svg.as_bytes()).map_or_else(|_| Pixels::new(1, 1, 1.0, vec![0; 4]), |p| p.pixels);
    MADE.with_borrow_mut(|m| m.insert(path.to_string(), p.clone()));
    p
}

// ---- Moving pictures ----

struct Source(CFRetained<CGImageSource>);

// SAFETY: an image source's data never changes here, and `Reel` lets one thread in at a time.
unsafe impl Send for Source {}

/// The frames of a GIF, WebP or animated PNG, decoded one at a time as they are shown.
pub struct Reel {
    source: Mutex<Source>,
    /// Seconds each frame stays.
    delays: Vec<f32>,
    /// Times it plays; 0 is forever.
    turns: usize,
    shown: AtomicUsize,
    size: (u32, u32),
}

impl Reel {
    fn of(src: &CGImageSource, size: (u32, u32)) -> Option<Self> {
        // SAFETY: only counts.
        let n = unsafe { src.count() };
        if n < 2 {
            return None;
        }
        // SAFETY: the dictionaries and numbers are the types ImageIO documents for these keys.
        let read = |p: Option<CFRetained<CFDictionary>>,
                    key: &dyn Fn(usize) -> &'static CFString| {
            let p = p?;
            let p = unsafe { p.cast_unchecked::<CFString, CFType>() };
            let kinds = unsafe {
                [
                    kCGImagePropertyGIFDictionary,
                    kCGImagePropertyPNGDictionary,
                    kCGImagePropertyWebPDictionary,
                ]
            };
            kinds.iter().enumerate().find_map(|(i, kind)| {
                let d = p.get(kind)?.downcast::<CFDictionary>().ok()?;
                let d = unsafe { d.cast_unchecked::<CFString, CFType>() };
                d.get(key(i))?.downcast_ref::<CFNumber>()?.as_f64()
            })
        };
        let delay = |i| unsafe {
            [
                kCGImagePropertyGIFUnclampedDelayTime,
                kCGImagePropertyAPNGUnclampedDelayTime,
                kCGImagePropertyWebPUnclampedDelayTime,
            ][i]
        };
        let count = |i| unsafe {
            [
                kCGImagePropertyGIFLoopCount,
                kCGImagePropertyAPNGLoopCount,
                kCGImagePropertyWebPLoopCount,
            ][i]
        };
        let delays = (0..n).map(|i| {
            let d = read(unsafe { src.properties_at_index(i, None) }, &delay).unwrap_or(0.1);
            // Browsers slow down the ones that ask for no delay at all.
            if d < 0.011 { 0.1 } else { d as f32 }
        });
        let delays = delays.collect();
        let turns = read(unsafe { src.properties(None) }, &count).map_or(1, |n| n as usize);
        Some(Self {
            // SAFETY: `src` is a live source; this retains it.
            source: Mutex::new(Source(objc2_core_foundation::Type::retain(src))),
            delays,
            turns,
            shown: AtomicUsize::new(0),
            size,
        })
    }

    /// How long until the next frame, or `None` once it has played its turns.
    pub fn wait(&self) -> Option<f32> {
        let at = self.shown.load(Relaxed);
        let done = self.turns > 0 && at + 1 >= self.turns * self.delays.len();
        (!done).then(|| self.delays[at % self.delays.len()])
    }

    /// Decodes the next frame. Off the main thread.
    pub fn next(&self) -> Option<Vec<u8>> {
        let at = (self.shown.load(Relaxed) + 1) % self.delays.len();
        let (w, h) = self.size;
        let bgra = autoreleasepool(|_| {
            let src = self.source.lock().ok()?;
            let img = thumbnail(&src.0, at)?;
            paint(w, h, |ctx| {
                CGContext::draw_image(Some(ctx), rect(w, h), Some(&img))
            })
            .ok()
        });
        self.shown.fetch_add(1, Relaxed);
        bgra
    }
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

/// macOS's own SVG drawing: enough for icons, but it misplaces text, so pictures go through WebKit.
fn paint_svg(bytes: &[u8]) -> Result<(u32, u32, f32, Vec<u8>, NSSize)> {
    let img = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(bytes))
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

/// Frame `i`, upright, with its long side at most `MAX_DECODE_DIM`.
fn thumbnail(src: &CGImageSource, i: usize) -> Option<CFRetained<CGImage>> {
    // SAFETY: the options are the types ImageIO documents for these keys.
    unsafe {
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
        src.thumbnail_at_index(i, Some(opts.as_opaque()))
    }
}

fn open_source(bytes: &[u8]) -> Option<CFRetained<CGImageSource>> {
    // SAFETY: there are no options to get wrong.
    unsafe { CGImageSource::with_data(&CFData::from_bytes(bytes), None) }
}

/// The long side of the first frame as the file has it.
fn long_side(src: &CGImageSource) -> Option<f32> {
    // SAFETY: a source's properties have string keys.
    let props = unsafe { src.properties_at_index(0, None)? };
    let props = unsafe { props.cast_unchecked::<CFString, CFType>() };
    let side = |k| props.get(k)?.downcast_ref::<CFNumber>()?.as_i64();
    // SAFETY: constants ImageIO exports.
    let (w, h) = unsafe { (kCGImagePropertyPixelWidth, kCGImagePropertyPixelHeight) };
    Some(side(w)?.max(side(h)?) as f32)
}

/// The size, the scale from full size, and the pixels as BGRA.
pub fn decode_raw(bytes: &[u8]) -> Result<(u32, u32, f32, Vec<u8>)> {
    let src = open_source(bytes).ok_or_else(|| anyhow!("image decode failed"))?;
    first(&src)
}

fn first(src: &CGImageSource) -> Result<(u32, u32, f32, Vec<u8>)> {
    let (img, long) = thumbnail(src, 0)
        .zip(long_side(src))
        .ok_or_else(|| anyhow!("image decode failed"))?;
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
                reel: None,
            });
        }
        let src = open_source(bytes).ok_or_else(|| anyhow!("image decode failed"))?;
        let (w, h, scale, bgra) = first(&src)?;
        Ok(Picture {
            reel: Reel::of(&src, (w, h)).map(Arc::new),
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

    #[test]
    fn a_picture_keeps_its_size_and_colour_and_junk_fails() {
        let png = include_bytes!("../../core/testdata/images/stats.png");
        let (w, h, scale, px) = decode_raw(png).unwrap();
        assert_eq!((w, h, scale), (1200, 760, 1.0));
        assert_eq!(px.len(), 1200 * 760 * 4);
        assert!(decode(b"garbage").is_err());
        assert!(decode(b"<svg").is_err());
    }

    #[test]
    fn a_gif_plays_its_frames_round() {
        // Red for 50 ms, then blue with no time given.
        let gif = b"\x47\x49\x46\x38\x39\x61\x02\x00\x02\x00\xf1\x00\x00\xff\x00\x00\x00\x00\xff\x00\xff\x00\x00\x00\x00\x21\xff\x0b\x4e\x45\x54\x53\x43\x41\x50\x45\x32\x2e\x30\x03\x01\x00\x00\x00\x21\xf9\x04\x04\x05\x00\x00\x00\x2c\x00\x00\x00\x00\x02\x00\x02\x00\x00\x02\x04\x04\x41\x10\x05\x00\x21\xf9\x04\x04\x00\x00\x00\x00\x2c\x00\x00\x00\x00\x02\x00\x02\x00\x00\x02\x04\x0c\xc3\x30\x05\x00\x3b";
        let src = open_source(gif).unwrap();
        let (w, h, _, first) = first(&src).unwrap();
        assert_eq!((w, h, &first[..4]), (2, 2, &[0, 0, 255, 255][..]));
        let reel = Reel::of(&src, (w, h)).unwrap();
        assert_eq!(reel.wait(), Some(0.05));
        assert_eq!(&reel.next().unwrap()[..4], &[255, 0, 0, 255]);
        assert_eq!(reel.wait(), Some(0.1));
        assert_eq!(&reel.next().unwrap()[..4], &[0, 0, 255, 255]);
        let png = include_bytes!("../../core/testdata/images/stats.png");
        let png = open_source(png).unwrap();
        assert!(Reel::of(&png, (1, 1)).is_none());
    }
}
