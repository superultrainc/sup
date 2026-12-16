//! Inline image extraction, disk caching (`~/.cache/sup/img`), and decoding into GPUI `RenderImage`.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use anyhow::{Result, anyhow, bail};
use gpui::RenderImage;
use image::Frame;
use regex::Regex;
use sha1::{Digest, Sha1};
use smallvec::SmallVec;

use crate::demo;
use crate::github::{self, cache_dir};
use crate::model::PrDetail;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageRef {
    pub start: usize,
    pub end: usize,
    pub url: String,
    pub alt: String,
    pub width: Option<u32>,
}

#[derive(Clone)]
pub struct LoadedImage {
    pub render: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone)]
pub enum ImageEntry {
    Loading,
    Ready(LoadedImage),
    Failed(String),
}

fn md_image_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"!\[([^\]]*)\]\(\s*<?([^)\s>]+)>?(?:\s+"[^"]*")?\s*\)"#).unwrap()
    })
}

fn html_img_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<img\b[^>]*>").unwrap())
}

fn img_src_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)\bsrc\s*=\s*["']([^"']+)["']"#).unwrap())
}

fn img_alt_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)\balt\s*=\s*["']([^"']*)["']"#).unwrap())
}

fn img_width_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)\bwidth\s*=\s*["']?(\d+)["']?(?:\s|/|>)?"#).unwrap())
}

fn emoji_img_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)\bclass\s*=\s*["'][^"']*\bemoji\b"#).unwrap())
}

fn html_comment_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)<!--.*?-->").unwrap())
}

pub fn clean_body(s: &str) -> String {
    let has_cr = s.contains('\r');
    let has_comment = s.contains("<!--");
    if !has_cr && !has_comment {
        return s.trim().to_string();
    }
    if !has_comment {
        return s.replace("\r\n", "\n").trim().to_string();
    }
    if !has_cr {
        return html_comment_re().replace_all(s, "").trim().to_string();
    }
    let normalized = s.replace("\r\n", "\n");
    html_comment_re()
        .replace_all(&normalized, "")
        .trim()
        .to_string()
}

pub fn find_images(body: &str) -> Vec<ImageRef> {
    let mut refs = Vec::new();
    for cap in md_image_re().captures_iter(body) {
        let m = cap.get(0).unwrap();
        let alt = cap.get(1).map(|g| g.as_str()).unwrap_or("").to_string();
        let url = cap.get(2).map(|g| g.as_str()).unwrap_or("").to_string();
        refs.push(ImageRef {
            start: m.start(),
            end: m.end(),
            url,
            alt,
            width: None,
        });
    }
    for m in html_img_re().find_iter(body) {
        let tag = m.as_str();
        let Some(src) = img_src_re().captures(tag).and_then(|c| c.get(1)) else {
            continue;
        };
        let alt = img_alt_re()
            .captures(tag)
            .and_then(|c| c.get(1))
            .map(|g| g.as_str().to_string())
            .unwrap_or_default();
        let width = img_width_re()
            .captures(tag)
            .and_then(|c| c.get(1))
            .and_then(|g| g.as_str().parse::<u32>().ok());
        refs.push(ImageRef {
            start: m.start(),
            end: m.end(),
            url: src.as_str().to_string(),
            alt,
            width,
        });
    }
    refs.sort_by_key(|r| r.start);
    refs
}

/// Lists non-emoji `<img src>` URLs from GitHub's `bodyHTML` (signed URLs for private repos).
pub fn html_image_srcs(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    for m in html_img_re().find_iter(html) {
        let tag = m.as_str();
        if emoji_img_re().is_match(tag) {
            continue;
        }
        if let Some(src) = img_src_re().captures(tag).and_then(|c| c.get(1)) {
            out.push(src.as_str().replace("&amp;", "&"));
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct ImageJob {
    pub key: String,
    pub download_url: String,
    pub alt: String,
}

/// Collects every image referenced anywhere in `detail`, pairing markdown URLs with signed `bodyHTML` URLs.
pub fn collect_detail_images(detail: &PrDetail) -> Vec<ImageJob> {
    let mut jobs = Vec::new();
    let mut push_from = |body: &str, html: &str| {
        let refs = find_images(&clean_body(body));
        let srcs = html_image_srcs(html);
        for (i, r) in refs.iter().enumerate() {
            let dl = if srcs.len() == refs.len() {
                srcs[i].clone()
            } else {
                r.url.clone()
            };
            jobs.push(ImageJob {
                key: r.url.clone(),
                download_url: dl,
                alt: r.alt.clone(),
            });
        }
    };
    push_from(&detail.body, &detail.body_html);
    for c in &detail.comments.nodes {
        push_from(&c.body, &c.body_html);
    }
    for r in &detail.reviews.nodes {
        push_from(&r.body, &r.body_html);
    }
    for t in &detail.review_threads.nodes {
        for c in &t.comments.nodes {
            push_from(&c.body, &c.body_html);
        }
    }
    jobs
}

pub fn image_cache_path(key: &str) -> PathBuf {
    let mut hasher = Sha1::new();
    hasher.update(key.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    cache_dir().join("img").join(hex)
}

/// Loads and decodes an image (demo embedded bytes, disk cache, or remote download) into a BGRA `RenderImage`.
pub fn load_render_image(key: &str, download_url: &str) -> Result<LoadedImage> {
    let bytes: Vec<u8> = if let Some(name) = download_url
        .strip_prefix("demo:")
        .or_else(|| key.strip_prefix("demo:"))
    {
        demo::demo_image_bytes(name)
            .ok_or_else(|| anyhow!("unknown demo image {name:?}"))?
            .to_vec()
    } else {
        let path = image_cache_path(key);
        if let Ok(cached) = fs::read(&path) {
            cached
        } else {
            let fetched = github::download_image(download_url)?;
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&path, &fetched);
            fetched
        }
    };

    decode_to_render_image(&bytes)
}

pub fn decode_to_render_image(bytes: &[u8]) -> Result<LoadedImage> {
    let img = image::load_from_memory(bytes).map_err(|e| anyhow!("image decode failed: {e}"))?;
    let mut rgba = img.into_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        bail!("empty image");
    }
    // GPUI's Metal atlas expects BGRA pixels.
    for px in rgba.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let frames = SmallVec::from_elem(Frame::new(rgba), 1);
    Ok(LoadedImage {
        render: Arc::new(RenderImage::new(frames)),
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_images_md_and_html() {
        let body = "Before\n![chart](demo:memory)\n<img width=\"400\" alt=\"cap\" src=\"https://example.com/a.png\">\nAfter";
        let refs = find_images(body);
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0].url, "demo:memory");
        assert_eq!(refs[0].alt, "chart");
        assert_eq!(refs[1].url, "https://example.com/a.png");
        assert_eq!(refs[1].alt, "cap");
        assert_eq!(refs[1].width, Some(400));
    }

    #[test]
    fn test_html_image_srcs_skips_emoji() {
        let html = r#"<img class="emoji" src="https://gh.com/e.png"><img src="https://private.gh/a.png?a=1&amp;b=2">"#;
        assert_eq!(
            html_image_srcs(html),
            vec!["https://private.gh/a.png?a=1&b=2"]
        );
    }

    #[test]
    fn test_decode_demo_image() {
        let loaded = load_render_image("demo:memory", "demo:memory").unwrap();
        assert!(loaded.width > 0 && loaded.height > 0);
    }
}
