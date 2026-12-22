//! Images in PR text: half blocks (two stacked pixels per cell) or kitty graphics.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError};

use anyhow::Result;
use image::codecs::gif::GifDecoder;
use image::{AnimationDecoder as _, ImageDecoder as _, ImageReader, Limits, RgbaImage};
use regex_lite::Regex;
use sup_core::images::{ImageRef, clean_body, find_images, html_image_srcs, load_image};
use sup_core::model::PrDetail;

use crate::style::{self, Color, Profile};
use crate::theme::theme;
use crate::{ansi, imgtable, kitty, markdown};

/// Decoded images kept for PRs that aren't on screen.
pub const MEMORY: usize = 256 << 20;
const MAX_SIZES: usize = 4;

/// Store key prefix for an image at natural size, for the gallery.
pub const FULL_PREFIX: &str = "full\0";

const MAX_ROWS: usize = 40;
const MAX_DIM: u64 = 1600;
// CSS px; GitHub's comment column shrinks wider images to this.
const BODY_WIDTH: u32 = 840;
const MAX_GIF_FRAMES: usize = 300;
// Faster frames are dropped to keep the payload small.
const MIN_GIF_FRAME_MS: u32 = 100;
// Decoded bytes per GIF; longer GIFs drop frames evenly.
const GIF_MEMORY: usize = 24 << 20;
// Pixels decoded per GIF, about 500 frames of 1080p; a tiny file can claim far more.
const MAX_GIF_PIXELS: u64 = 1 << 30;
const MAX_LOADS: u32 = 4;

static KITTY: AtomicBool = AtomicBool::new(false);
static CELL_W: AtomicU32 = AtomicU32::new(10);
static CELL_H: AtomicU32 = AtomicU32::new(20);

/// Call once at startup, before any load.
pub fn configure(kitty: bool, cell_px: (u32, u32)) {
    KITTY.store(kitty, Ordering::Relaxed);
    if cell_px.0 > 0 && cell_px.1 > 0 {
        CELL_W.store(cell_px.0, Ordering::Relaxed);
        CELL_H.store(cell_px.1, Ordering::Relaxed);
    }
}

pub fn kitty_enabled() -> bool {
    KITTY.load(Ordering::Relaxed)
}

pub(crate) fn cell_px() -> (usize, usize) {
    (
        CELL_W.load(Ordering::Relaxed) as usize,
        CELL_H.load(Ordering::Relaxed) as usize,
    )
}

#[derive(Clone)]
pub struct Job {
    pub store_key: String,
    /// The markdown URL, which is stable and names the disk cache entry.
    pub key: String,
    /// What we download; may be signed.
    pub url: String,
    /// The img tag's width in CSS px, 0 if unset.
    pub width: u32,
    /// Natural size for the gallery, not GitHub's.
    pub full: bool,
}

pub struct Loaded {
    pub key: String,
    pub entry: Entry,
}

#[derive(Clone)]
pub enum Entry {
    Loading,
    Failed,
    Ready(Arc<Image>),
}

pub struct Image {
    pub(crate) rgba: RgbaImage,
    pub(crate) kitty_b64: String,
    /// Width GitHub draws it at, in CSS px.
    pub(crate) css_w: u32,
    /// Animated GIF frames after the first, kitty only.
    pub(crate) frames: Vec<GifFrame>,
    /// First frame's delay in ms.
    pub(crate) delay: u32,
}

impl Image {
    fn bytes(&self) -> usize {
        let frames: usize = self.frames.iter().map(|f| f.b64.len()).sum();
        self.rgba.as_raw().len() + self.kitty_b64.len() + frames
    }
}

pub(crate) struct GifFrame {
    /// PNG of only the region that changed.
    pub(crate) b64: String,
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) delay: u32,
}

pub enum Status {
    Missing,
    Loading,
    Failed,
    Ready,
}

#[derive(Default)]
struct Store {
    entries: HashMap<String, Entry>,
    // markdown URL -> download URL
    sources: HashMap<String, String>,
    // Half-block lines per store key, by (cols, max rows).
    renders: HashMap<String, HashMap<(usize, usize), Vec<String>>>,
}

thread_local! {
    static STORE: RefCell<Store> = RefCell::default();
}

fn bodies(d: &PrDetail) -> impl Iterator<Item = (&str, &str)> {
    std::iter::once((d.body.as_str(), d.body_html.as_str()))
        .chain(
            d.comments
                .nodes
                .iter()
                .map(|c| (c.body.as_str(), c.body_html.as_str())),
        )
        .chain(
            d.reviews
                .nodes
                .iter()
                .map(|r| (r.body.as_str(), r.body_html.as_str())),
        )
        .chain(
            d.review_threads
                .nodes
                .iter()
                .flat_map(|t| &t.comments.nodes)
                .map(|c| (c.body.as_str(), c.body_html.as_str())),
        )
}

// core reads width="50%" as 50 px; a percentage is not a CSS px width.
fn px_width(body: &str, r: &ImageRef) -> Option<u32> {
    static PERCENT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\bwidth\s*=\s*["']?\d+%"#).unwrap());
    r.width.filter(|_| !PERCENT.is_match(&body[r.start..r.end]))
}

/// Jobs for every image in the PR not yet loaded; `retry_failed` is for fresh data, whose signed URLs are new.
pub fn queue(detail: &PrDetail, retry_failed: bool) -> Vec<Job> {
    STORE.with_borrow_mut(|store| {
        let mut jobs = Vec::new();
        for (body, html) in bodies(detail) {
            let body = clean_body(body);
            let refs = find_images(&body);
            if refs.is_empty() {
                continue;
            }
            let srcs = html_image_srcs(html);
            for (i, r) in refs.iter().enumerate() {
                match store.entries.get(&r.url) {
                    Some(Entry::Failed) if retry_failed => {}
                    Some(_) => continue,
                    None => {}
                }
                let url = if srcs.len() == refs.len() {
                    srcs[i].clone()
                } else {
                    r.url.clone()
                };
                store.entries.insert(r.url.clone(), Entry::Loading);
                store.sources.insert(r.url.clone(), url.clone());
                jobs.push(Job {
                    store_key: r.url.clone(),
                    key: r.url.clone(),
                    url,
                    width: px_width(&body, r).unwrap_or(0),
                    full: false,
                });
            }
        }
        jobs
    })
}

/// Forgets decoded images once they pass `budget` bytes, except those in the PRs
/// on screen. They reload from disk when next shown.
pub fn free(on_screen: &[Arc<PrDetail>], budget: usize) {
    STORE.with_borrow_mut(|store| {
        let ready = store.entries.values().filter_map(|e| match e {
            Entry::Ready(img) => Some(img.bytes()),
            _ => None,
        });
        if ready.sum::<usize>() <= budget {
            return;
        }
        let keep: HashSet<String> = on_screen
            .iter()
            .flat_map(|d| bodies(d))
            .flat_map(|(body, _)| find_images(&clean_body(body)))
            .map(|r| r.url)
            .collect();
        let kept = |key: &str| keep.contains(key.strip_prefix(FULL_PREFIX).unwrap_or(key));
        store
            .entries
            .retain(|key, e| !matches!(e, Entry::Ready(_)) || kept(key));
        store.renders.retain(|key, _| kept(key));
    });
}

/// The gallery's natural-size load, or `None` if it's loaded or on its way.
pub fn full_job(r: &ImageRef) -> Option<Job> {
    let store_key = format!("{FULL_PREFIX}{}", r.url);
    STORE.with_borrow_mut(|store| {
        if matches!(
            store.entries.get(&store_key),
            Some(Entry::Loading | Entry::Ready(_))
        ) {
            return None;
        }
        store.entries.insert(store_key.clone(), Entry::Loading);
        let url = store.sources.get(&r.url).unwrap_or(&r.url).clone();
        Some(Job {
            store_key,
            key: r.url.clone(),
            url,
            width: 0,
            full: true,
        })
    })
}

struct Slot;

static BUSY: (Mutex<u32>, Condvar) = (Mutex::new(0), Condvar::new());

impl Slot {
    fn acquire() -> Slot {
        let busy = BUSY.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut busy = BUSY
            .1
            .wait_while(busy, |n| *n >= MAX_LOADS)
            .unwrap_or_else(PoisonError::into_inner);
        *busy += 1;
        Slot
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        *BUSY.0.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        BUSY.1.notify_one();
    }
}

/// Reads or downloads, decodes and scales one image; blocks, so call from a worker.
pub fn load(job: &Job) -> Loaded {
    let _slot = Slot::acquire();
    let kitty = kitty_enabled();
    let entry = match load_image(&job.key, &job.url, |data| {
        decode(data, job.width, job.full, kitty)
    }) {
        Ok(img) => Entry::Ready(Arc::new(img)),
        Err(_) => Entry::Failed,
    };
    Loaded {
        key: job.store_key.clone(),
        entry,
    }
}

pub fn store_loaded(l: Loaded) {
    STORE.with_borrow_mut(|store| {
        store.renders.remove(&l.key);
        store.entries.insert(l.key, l.entry);
    });
}

pub fn status(key: &str) -> Status {
    STORE.with_borrow(|s| match s.entries.get(key) {
        None => Status::Missing,
        Some(Entry::Loading) => Status::Loading,
        Some(Entry::Failed) => Status::Failed,
        Some(Entry::Ready(_)) => Status::Ready,
    })
}

pub fn source_url(key: &str) -> String {
    let key = key.strip_prefix(FULL_PREFIX).unwrap_or(key);
    STORE.with_borrow(|s| s.sources.get(key).map_or(key, String::as_str).to_string())
}

// Decompression bombs must fail instead of taking the machine's memory.
fn limits() -> Limits {
    let mut l = Limits::default();
    l.max_image_width = Some(8000);
    l.max_image_height = Some(8000);
    l.max_alloc = Some(256 << 20);
    l
}

fn decode(data: &[u8], width: u32, full: bool, kitty: bool) -> Result<Image> {
    let mut reader = ImageReader::new(Cursor::new(data)).with_guessed_format()?;
    reader.limits(limits());
    let natural = reader.decode()?.into_rgba8();
    let (w, h) = natural.dimensions();
    let delays = if kitty {
        gif_delays(data).filter(|d| d.len() > 1)
    } else {
        None
    };
    let mut css_w = css_width(width, w);
    // The terminal keeps every GIF frame decoded, so no Retina scale for those.
    let mut scale = if delays.is_some() { 1 } else { 2 };
    if full {
        (css_w, scale) = (w, 1);
    }
    let (tw, th) = payload_size(w, h, css_w, scale);
    let rgba = if tw >= w && th >= h {
        natural
    } else {
        resample(&natural, tw, th)
    };
    let kitty_b64 = if kitty {
        kitty::encode(&rgba)
    } else {
        String::new()
    };
    let (frames, delay) = delays
        .and_then(|d| gif_frames(data, &d, tw, th))
        .unwrap_or_default();
    Ok(Image {
        rgba,
        kitty_b64,
        css_w,
        frames,
        delay,
    })
}

/// How wide GitHub draws an image: its width attribute, else its own width, never wider than the column.
fn css_width(attr: u32, natural: u32) -> u32 {
    if attr > 0 { attr } else { natural }.min(BODY_WIDTH)
}

/// Pixels worth keeping: `scale` times the CSS width, never upscaled, at most 1600 a side.
fn payload_size(w: u32, h: u32, css_w: u32, scale: u32) -> (u32, u32) {
    let (w, h) = (u64::from(w), u64::from(h));
    let mut tw = w.min(u64::from(scale) * u64::from(css_w));
    let mut th = (h * tw / w.max(1)).max(1);
    let side = tw.max(th);
    if side > MAX_DIM {
        (tw, th) = ((tw * MAX_DIM / side).max(1), (th * MAX_DIM / side).max(1));
    }
    (tw as u32, th as u32)
}

/// The source pixels `[from, to)` that output pixel `i` of `n` covers along a side of `len`.
fn span(i: usize, len: usize, n: usize) -> (usize, usize) {
    let from = i * len / n;
    (from, ((i + 1) * len / n).max(from + 1))
}

/// Box-filters `img` down to `w` x `h` (never up).
pub(crate) fn resample(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (sw, sh) = (img.width() as usize, img.height() as usize);
    let (w, h) = (w as usize, h as usize);
    if w >= sw && h >= sh {
        return img.clone();
    }
    let src = img.as_raw();
    let mut out = vec![0u8; w * h * 4];
    for (i, px) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x0, x1) = span(i % w, sw, w);
        let (y0, y1) = span(i / w, sh, h);
        // Sampling keeps huge images fast.
        let (sx, sy) = (((x1 - x0) / 4).max(1), ((y1 - y0) / 4).max(1));
        let (mut sum, mut alpha, mut n) = ([0u64; 3], 0u64, 0u64);
        for y in (y0..y1).step_by(sy) {
            for x in (x0..x1).step_by(sx) {
                let p = &src[(y * sw + x) * 4..][..4];
                let a = u64::from(p[3]);
                for c in 0..3 {
                    sum[c] += u64::from(p[c]) * a;
                }
                alpha += a;
                n += 1;
            }
        }
        // A fully transparent box stays zeroed.
        if let Some(mean) = alpha.checked_div(n).filter(|_| alpha > 0) {
            for c in 0..3 {
                px[c] = (sum[c] / alpha) as u8;
            }
            px[3] = mean as u8;
        }
    }
    RgbaImage::from_raw(w as u32, h as u32, out).expect("buffer matches its size")
}

/// Each frame's delay in centiseconds, read from the block structure without decoding pixels.
fn gif_delays(data: &[u8]) -> Option<Vec<u16>> {
    // Color table bytes announced by a flags byte.
    let table = |flags: u8| {
        if flags & 0x80 != 0 {
            3 << ((flags & 7) + 1)
        } else {
            0
        }
    };
    let skip_blocks = |mut at: usize| loop {
        let n = usize::from(*data.get(at)?);
        at += n + 1;
        if n == 0 {
            return Some(at);
        }
    };
    if !data.starts_with(b"GIF8") {
        return None;
    }
    let mut at = 13 + table(*data.get(10)?);
    let (mut delays, mut next) = (Vec::new(), 0);
    loop {
        match *data.get(at)? {
            0x21 => {
                if *data.get(at + 1)? == 0xf9 {
                    next = u16::from_le_bytes([*data.get(at + 4)?, *data.get(at + 5)?]);
                }
                at = skip_blocks(at + 2)?;
            }
            0x2c => {
                // Descriptor, optional color table, then the LZW code size byte.
                at = skip_blocks(at + 11 + table(*data.get(at + 9)?))?;
                delays.push(std::mem::take(&mut next));
            }
            0x3b => return Some(delays),
            _ => return None,
        }
    }
}

/// The frames after the first as changed regions at `w` x `h`, and the first frame's delay.
fn gif_frames(data: &[u8], delays: &[u16], w: u32, h: u32) -> Option<(Vec<GifFrame>, u32)> {
    let mut decoder = GifDecoder::new(Cursor::new(data)).ok()?;
    decoder.set_limits(limits()).ok()?;
    let count = delays.len().min(MAX_GIF_FRAMES);
    let (full_w, full_h) = decoder.dimensions();
    if u64::from(full_w) * u64::from(full_h) * count as u64 > MAX_GIF_PIXELS {
        return None;
    }
    let ms = |i: usize| (u32::from(delays[i]) * 10).max(20);
    let total: u32 = (0..count).map(ms).sum();
    let fit = (GIF_MEMORY / (w as usize * h as usize * 4)).max(2) as u32;
    let gap = MIN_GIF_FRAME_MS.max(total / fit);

    let mut first = ms(0);
    let mut out: Vec<GifFrame> = Vec::new();
    let mut shown: Option<RgbaImage> = None;
    for (i, frame) in decoder.into_frames().take(count).enumerate() {
        let full = frame.ok()?.into_buffer();
        let scaled = || {
            if (w, h) == full.dimensions() {
                full.clone()
            } else {
                resample(&full, w, h)
            }
        };
        let Some(prev) = shown.as_mut() else {
            shown = Some(scaled());
            continue;
        };
        let last = out.last_mut().map_or(&mut first, |f| &mut f.delay);
        if *last < gap {
            *last += ms(i);
            continue;
        }
        let cur = scaled();
        // Frames that change nothing extend the previous one.
        let Some((x, y, rw, rh)) = changed_rect(prev, &cur) else {
            *last += ms(i);
            continue;
        };
        let part = image::imageops::crop_imm(&cur, x, y, rw, rh).to_image();
        out.push(GifFrame {
            b64: kitty::encode(&part),
            x,
            y,
            delay: ms(i),
        });
        *prev = cur;
    }
    Some((out, first))
}

/// The smallest `(x, y, w, h)` holding every pixel that differs between two same-size images.
fn changed_rect(a: &RgbaImage, b: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let stride = a.width() as usize * 4;
    let (mut x0, mut x1, mut y0, mut y1) = (usize::MAX, 0, usize::MAX, 0);
    let rows = a.as_raw().chunks_exact(stride);
    for (y, (ra, rb)) in rows.zip(b.as_raw().chunks_exact(stride)).enumerate() {
        if ra == rb {
            continue;
        }
        let differs = |(p, q): (&[u8; 4], &[u8; 4])| p != q;
        let mut pixels = ra.as_chunks::<4>().0.iter().zip(rb.as_chunks::<4>().0);
        let left = pixels.position(differs)?;
        let right = pixels.rposition(differs).map_or(left, |i| left + 1 + i);
        (x0, x1) = (x0.min(left), x1.max(right + 1));
        (y0, y1) = (y0.min(y), y + 1);
    }
    (y1 > 0).then(|| (x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))
}

fn cols_for(css_w: u32, max_cols: usize, cell_w: usize) -> usize {
    (css_w as usize)
        .div_ceil(cell_w)
        .max(1)
        .min(max_cols.max(1))
}

/// How many cells wide GitHub's size for the image is, at most `max_cols`.
pub(crate) fn image_cols(img: &Image, max_cols: usize) -> usize {
    let w = if img.css_w > 0 {
        img.css_w
    } else {
        img.rgba.width()
    };
    cols_for(w, max_cols, cell_px().0)
}

/// The file name an image URL ends in.
pub fn label(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let path = match path.split_once("://") {
        Some((_, rest)) => rest.split_once('/').map_or("", |(_, p)| p),
        None => path.strip_prefix("demo:").unwrap_or(path),
    };
    let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let mut out = Vec::with_capacity(name.len());
    let mut bytes = name.as_bytes();
    while let Some((&b, rest)) = bytes.split_first() {
        let hex = (b == b'%')
            .then(|| rest.get(..2))
            .flatten()
            .and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        out.push(hex.unwrap_or(b));
        bytes = &rest[if hex.is_some() { 2 } else { 0 }..];
    }
    if out.is_empty() {
        return ".".to_string();
    }
    printable(&String::from_utf8_lossy(&out))
}

// Percent escapes and multi-line alt text must not put control characters on screen.
fn printable(s: &str) -> String {
    s.replace(char::is_control, " ")
}

/// An image at most `width` x `max_rows` cells, or a one-line placeholder.
pub fn image_lines_sized(r: &ImageRef, width: usize, max_rows: usize) -> Vec<String> {
    let muted = style::fg(theme().muted);
    let name = if r.alt.is_empty() {
        label(r.url.strip_prefix(FULL_PREFIX).unwrap_or(&r.url))
    } else {
        printable(&r.alt)
    };
    let note = |room: usize, suffix: &str| {
        // The name keeps at least its "…", so the note never reads as nameless.
        let name = ansi::ellipsis(&name, width.saturating_sub(room).max(1));
        vec![muted.render(&ansi::ellipsis(&format!("▣ {name}{suffix}"), width))]
    };
    STORE.with_borrow_mut(|store| {
        let img = match store.entries.get(&r.url) {
            None | Some(Entry::Loading) => return note(13, " · loading…"),
            Some(Entry::Failed) => return note(24, " · image unavailable"),
            Some(Entry::Ready(img)) => img,
        };
        if kitty_enabled() {
            return kitty::image_lines(&r.url, img, width, max_rows);
        }
        let profile = style::profile();
        if profile == Profile::Plain {
            return note(2, "");
        }
        let cols = image_cols(img, width);
        let sizes = store.renders.entry(r.url.clone()).or_default();
        // Dragging the window edge would otherwise keep every width passed.
        if sizes.len() >= MAX_SIZES && !sizes.contains_key(&(cols, max_rows)) {
            sizes.clear();
        }
        sizes
            .entry((cols, max_rows))
            .or_insert_with(|| half_blocks(&img.rgba, cols, max_rows, theme().page, profile))
            .clone()
    })
}

pub(crate) fn image_lines(r: &ImageRef, width: usize) -> Vec<String> {
    image_lines_sized(r, width, MAX_ROWS)
}

// The painter cache never frees, so pixels must snap to the terminal's palette first.
fn palette_color(c: [u8; 3], profile: Profile) -> Color {
    let range = if profile == Profile::Ansi16 {
        0..=15u8
    } else {
        16..=255
    };
    let distance = |i: &u8| {
        let p = style::palette_rgb(*i);
        let d = |a: u8, b: u8| i32::from(a.abs_diff(b)).pow(2);
        2 * d(c[0], p.0) + 4 * d(c[1], p.1) + 3 * d(c[2], p.2)
    };
    Color::Idx(range.min_by_key(distance).unwrap_or(0))
}

/// Area-averages `img` into rows of ▀ cells; cells are twice as tall as wide, so this keeps the aspect.
fn half_blocks(
    img: &RgbaImage,
    max_cols: usize,
    max_rows: usize,
    page: (u8, u8, u8),
    profile: Profile,
) -> Vec<String> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let mut cols = max_cols.clamp(1, w);
    let mut rows = (h * cols / w).div_ceil(2);
    if rows > max_rows {
        rows = max_rows;
        cols = (w * rows * 2 / h).max(1);
    }
    let rows = rows.max(1);
    let (pw, ph) = (cols, rows * 2);
    let bg = [page.0, page.1, page.2].map(u32::from);
    let src = img.as_raw();
    let mut px = vec![[0u8; 3]; pw * ph];
    for (i, out) in px.iter_mut().enumerate() {
        let (x0, x1) = span(i % pw, w, pw);
        let (y0, y1) = span(i / pw, h, ph);
        // At most a few samples per cell; big screenshots stay fast.
        let (sx, sy) = (((x1 - x0) / 4).max(1), ((y1 - y0) / 4).max(1));
        let (mut sum, mut n) = ([0u32; 3], 0u32);
        for y in (y0..y1).step_by(sy) {
            for x in (x0..x1).step_by(sx) {
                let p = &src[(y * w + x) * 4..][..4];
                let a = u32::from(p[3]);
                // Transparent pixels blend onto the page background.
                for c in 0..3 {
                    sum[c] += ((u32::from(p[c]) * 257 * a / 255) >> 8) + bg[c] * (255 - a) / 255;
                }
                n += 1;
            }
        }
        *out = sum.map(|s| (s / n).min(255) as u8);
    }
    px.chunks_exact(pw * 2)
        .map(|pair| {
            let (top, bottom) = pair.split_at(pw);
            let mut line = String::with_capacity(pw * 40);
            for (t, b) in top.iter().zip(bottom) {
                if profile == Profile::TrueColor {
                    use std::fmt::Write as _;
                    let _ = write!(
                        line,
                        "\x1b[38;2;{};{};{}m\x1b[48;2;{};{};{}m▀",
                        t[0], t[1], t[2], b[0], b[1], b[2]
                    );
                } else {
                    style::sty(
                        palette_color(*t, profile),
                        palette_color(*b, profile),
                        false,
                        false,
                    )
                    .push(&mut line, "▀");
                }
            }
            if profile == Profile::TrueColor {
                line.push_str("\x1b[0m");
            }
            line
        })
        .collect()
}

/// Markdown with images inline between text runs, and image tables laid out as GitHub shows them.
pub fn rich_body(body: &str, width: usize) -> Vec<String> {
    let body = clean_body(body);
    if find_images(&body).is_empty() {
        return markdown::markdown_lines(&body, width).to_vec();
    }
    let mut out = Vec::new();
    for chunk in imgtable::split_image_tables(&body) {
        let lines = match chunk {
            imgtable::Chunk::Text(t) => inline_images(&t, width),
            imgtable::Chunk::Table(rows) => imgtable::image_table_lines(&rows, width),
        };
        if lines.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(String::new());
        }
        out.extend(lines);
    }
    out
}

/// Markdown with each image on its own lines.
fn inline_images(body: &str, width: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut pos = 0;
    let mut refs = find_images(body).into_iter().peekable();
    while let Some(r) = refs.next() {
        if r.start < pos {
            continue;
        }
        let text = markdown::markdown_lines(&body[pos..r.start], width);
        if !text.is_empty() {
            out.extend_from_slice(&text);
            out.push(String::new());
        }
        // Images separated only by spaces or one newline sit side by side, as on GitHub.
        pos = r.end;
        let mut row = vec![r];
        while let Some(next) = refs.next_if(|n| {
            body.get(pos..n.start)
                .is_some_and(|gap| gap.trim().is_empty() && !gap.contains("\n\n"))
        }) {
            pos = next.end;
            row.push(next);
        }
        out.extend(imgtable::image_row(&row, width));
        out.push(String::new());
    }
    out.extend_from_slice(&markdown::markdown_lines(&body[pos..], width));
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    out
}

/// Every image in the PR once, in the order the conversation loads them.
pub fn pr_images(d: &PrDetail) -> Vec<ImageRef> {
    let mut seen = HashSet::new();
    bodies(d)
        .flat_map(|(body, _)| find_images(&clean_body(body)))
        .filter(|r| seen.insert(r.url.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Frame, ImageFormat, Rgba};
    use sup_core::model::Comment;

    use super::*;

    const PAGE: (u8, u8, u8) = (13, 17, 23);

    fn png(img: &RgbaImage) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, ImageFormat::Png).unwrap();
        buf.into_inner()
    }

    /// `n` flat frames alternating black and white, 100ms apart.
    fn gif(side: u32, n: usize) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut enc = GifEncoder::new_with_speed(&mut buf, 30);
        for i in 0..n {
            let v = if i % 2 == 0 { 0 } else { 255 };
            let img = RgbaImage::from_pixel(side, side, Rgba([v, v, v, 255]));
            let frame = Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms(100, 1));
            enc.encode_frame(frame).unwrap();
        }
        drop(enc);
        buf
    }

    fn reference(url: &str) -> ImageRef {
        ImageRef {
            start: 0,
            end: 0,
            url: url.into(),
            alt: String::new(),
            width: None,
        }
    }

    #[test]
    fn half_blocks_fit_the_box() {
        let img = RgbaImage::from_fn(400, 200, |x, y| Rgba([x as u8, y as u8, 100, 255]));
        let lines = half_blocks(&img, 80, 40, PAGE, Profile::TrueColor);
        // 400x200 at 80 cols is 80x40 pixels, so 20 rows of two.
        assert_eq!(lines.len(), 20);
        assert!(lines.iter().all(|l| ansi::width(l) == 80));
        let tall = RgbaImage::new(100, 1000);
        assert_eq!(
            half_blocks(&tall, 80, 10, PAGE, Profile::TrueColor).len(),
            10
        );
    }

    #[test]
    fn transparent_pixels_show_the_page_and_low_profiles_use_palette_codes() {
        let img = RgbaImage::new(2, 2);
        let full = half_blocks(&img, 2, 2, PAGE, Profile::TrueColor);
        assert!(full[0].starts_with("\x1b[38;2;13;17;23m\x1b[48;2;13;17;23m▀"));
        let low = half_blocks(&img, 2, 2, PAGE, Profile::Ansi256);
        assert!(!low[0].contains("38;2;"), "{:?}", low[0]);
        assert_eq!(ansi::width(&low[0]), 2);
    }

    #[test]
    fn big_images_are_scaled_down_with_a_kitty_payload() {
        let img = decode(&png(&RgbaImage::new(4000, 3000)), 0, false, true).unwrap();
        let (w, h) = img.rgba.dimensions();
        assert!((1500..=1600).contains(&w) && h <= 1600, "{w}x{h}");
        assert!(!img.kitty_b64.is_empty());
    }

    #[test]
    fn oversized_images_are_refused() {
        assert!(decode(&png(&RgbaImage::new(8001, 1)), 0, false, false).is_err());
    }

    #[test]
    fn images_are_sized_like_github() {
        let body = r#"<img src="a.png" width="420"> <img width=280 src="b.png"/> <img src="c.png" width="50%"> ![d](d.png)"#;
        let widths: Vec<_> = find_images(body)
            .iter()
            .map(|r| px_width(body, r).unwrap_or(0))
            .collect();
        assert_eq!(widths, [420, 280, 0, 0]);
        assert_eq!(css_width(0, 2400), BODY_WIDTH);
        assert_eq!(payload_size(735, 1600, 280, 2), (560, 1219));
        assert_eq!(payload_size(360, 783, 280, 2), (360, 783), "never upscaled");
        assert_eq!(cols_for(420, 100, 8), 53);
    }

    #[test]
    fn animated_gifs_send_looping_frames() {
        let img = decode(&gif(20, 3), 0, false, true).unwrap();
        assert_eq!((img.frames.len(), img.delay), (2, 100));
        kitty::image_lines("anim", &img, 60, 40);
        let out = kitty::take_pending();
        assert!(out.contains("a=f,") && out.contains("c=2") && out.contains("s=3"));
        assert!(
            decode(&gif(20, 3), 0, false, false)
                .unwrap()
                .frames
                .is_empty()
        );
    }

    #[test]
    fn gif_frames_carry_only_the_changed_region_at_the_target_size() {
        let mut buf = Vec::new();
        let mut enc = GifEncoder::new_with_speed(&mut buf, 30);
        for i in 0..2 {
            let mut img = RgbaImage::from_pixel(40, 40, Rgba([0, 0, 0, 255]));
            if i == 1 {
                for (x, y) in (20..30).flat_map(|x| (10..20).map(move |y| (x, y))) {
                    img.put_pixel(x, y, Rgba([255, 255, 255, 255]));
                }
            }
            let frame = Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms(100, 1));
            enc.encode_frame(frame).unwrap();
        }
        drop(enc);
        let delays = gif_delays(&buf).unwrap();
        assert_eq!(delays, [10, 10]);
        let (frames, _) = gif_frames(&buf, &delays, 20, 20).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!((frames[0].x, frames[0].y), (10, 5));
        let png = base64::engine::general_purpose::STANDARD
            .decode(&frames[0].b64)
            .unwrap();
        let part = image::load_from_memory(&png).unwrap();
        assert_eq!((part.width(), part.height()), (5, 5));
    }

    #[test]
    fn long_gifs_drop_frames_to_fit_memory() {
        let data = gif(300, 300);
        let delays = gif_delays(&data).unwrap();
        let (frames, _) = gif_frames(&data, &delays, 300, 300).unwrap();
        let bytes = (frames.len() + 1) * 300 * 300 * 4;
        assert!(
            bytes <= GIF_MEMORY && frames.len() >= 10,
            "{}",
            frames.len()
        );
    }

    #[test]
    fn labels_are_file_names_without_control_characters() {
        assert_eq!(label("https://x.test/a/shot.png?jwt=1"), "shot.png");
        assert_eq!(label("https://x.test/a/my%20shot%1b.png"), "my shot .png");
        assert_eq!(label("demo:memory"), "memory");
    }

    #[test]
    fn queue_loads_each_image_once_and_retries_only_failures() {
        let d = PrDetail {
            body: "![a](demo:memory) ![b](demo:nope)".into(),
            comments: sup_core::model::Nodes {
                nodes: vec![Comment {
                    body: "again ![a](demo:memory)".into(),
                    ..Default::default()
                }],
            },
            ..Default::default()
        };
        assert_eq!(pr_images(&d).len(), 2);
        let jobs = queue(&d, false);
        assert_eq!(jobs.len(), 2);
        assert!(queue(&d, true).is_empty(), "in flight");
        assert!(image_lines(&reference("demo:memory"), 80)[0].contains("loading…"));
        for job in &jobs {
            store_loaded(load(job));
        }
        assert!(matches!(status("demo:memory"), Status::Ready));
        assert!(matches!(status("demo:nope"), Status::Failed));
        assert!(image_lines(&reference("demo:nope"), 80)[0].contains("image unavailable"));
        assert!(image_lines(&reference("demo:memory"), 80).len() > 1);
        assert!(queue(&d, false).is_empty());
        assert_eq!(queue(&d, true).len(), 1);
    }

    #[test]
    fn frees_only_images_off_screen() {
        let pr = |url: &str| {
            Arc::new(PrDetail {
                body: format!("![x]({url})"),
                ..Default::default()
            })
        };
        let (old, open) = (pr("demo:memory"), pr("demo:stats"));
        for job in queue(&old, false).iter().chain(&queue(&open, false)) {
            store_loaded(load(job));
        }
        free(std::slice::from_ref(&open), MEMORY);
        assert!(matches!(status("demo:memory"), Status::Ready));
        free(std::slice::from_ref(&open), 0);
        assert!(matches!(status("demo:memory"), Status::Missing));
        assert!(matches!(status("demo:stats"), Status::Ready));
        assert_eq!(queue(&old, false).len(), 1, "loads again when opened");
    }

    #[test]
    fn gallery_loads_natural_size_under_its_own_key() {
        let r = reference("demo:stats");
        let job = full_job(&r).unwrap();
        assert!(full_job(&r).is_none(), "already loading");
        assert_eq!(job.store_key, "full\0demo:stats");
        assert_eq!(source_url(&job.store_key), "demo:stats");
        store_loaded(load(&job));
        assert!(matches!(status(&job.store_key), Status::Ready));
        assert!(matches!(status(&r.url), Status::Missing));
    }
}
