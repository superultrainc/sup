//! Inline image extraction, disk caching (`~/.cache/sup/img`), and decoding into GPUI `RenderImage`.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use anyhow::{Result, anyhow, bail};
use gpui::RenderImage;
use image::Frame;
use regex_lite::Regex;
use sha1::{Digest, Sha1};
use smallvec::SmallVec;

use crate::demo;
use crate::diffparse::DiffFile;
use crate::github::{self, cache_dir};
use crate::model::{PR, PrDetail};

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

fn html_picture_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<picture\b[^>]*>(.*?)</picture>").unwrap())
}

fn html_source_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<source\b[^>]*>").unwrap())
}

fn srcset_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)\bsrcset\s*=\s*["']([^"']+)["']"#).unwrap())
}

fn media_dark_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)prefers-color-scheme\s*:\s*dark").unwrap())
}

fn media_light_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)prefers-color-scheme\s*:\s*light").unwrap())
}

/// Resolves `<picture><source ...><img ...></picture>` blocks into a single `<img ...>` tag
/// choosing the dark or light `srcset` matching `is_dark`.
pub fn resolve_picture_tags(body: &str, is_dark: bool) -> String {
    if !body.contains("<picture") && !body.contains("<PICTURE") {
        return body.to_string();
    }
    html_picture_re()
        .replace_all(body, |caps: &regex_lite::Captures| {
            let inner = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            let mut chosen_src: Option<String> = None;
            for sm in html_source_re().find_iter(inner) {
                let tag = sm.as_str();
                let matches_theme = if is_dark {
                    media_dark_re().is_match(tag)
                } else {
                    media_light_re().is_match(tag)
                };
                if matches_theme
                    && let Some(src) = srcset_re().captures(tag).and_then(|c| c.get(1))
                {
                    let url = src
                        .as_str()
                        .split(',')
                        .next()
                        .unwrap_or("")
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .replace("&amp;", "&");
                    if !url.is_empty() {
                        chosen_src = Some(url);
                        break;
                    }
                }
            }
            let img_tag = html_img_re()
                .find(inner)
                .map(|m| m.as_str())
                .unwrap_or("");
            let alt = img_alt_re()
                .captures(img_tag)
                .and_then(|c| c.get(1))
                .map(|g| g.as_str())
                .unwrap_or("");
            let width = img_width_re()
                .captures(img_tag)
                .and_then(|c| c.get(1))
                .map(|g| g.as_str());
            let fallback_src = img_src_re()
                .captures(img_tag)
                .and_then(|c| c.get(1))
                .map(|g| g.as_str().replace("&amp;", "&"));
            let Some(url) = chosen_src.or(fallback_src) else {
                return String::new();
            };
            match width {
                Some(w) => format!(r#"<img alt="{alt}" width="{w}" src="{url}">"#),
                None => format!(r#"<img alt="{alt}" src="{url}">"#),
            }
        })
        .into_owned()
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
    let has_md = body.contains("![");
    let has_html = body
        .as_bytes()
        .windows(4)
        .any(|w| w.eq_ignore_ascii_case(b"<img"));
    if !has_md && !has_html {
        return Vec::new();
    }
    let mut refs = Vec::new();
    if has_md {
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
    }
    if has_html {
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
    }
    if refs.len() > 1 {
        refs.sort_by_key(|r| r.start);
    }
    refs
}

/// Lists non-emoji `<img src>` URLs from GitHub's `bodyHTML` (signed URLs for private repos).
pub fn html_image_srcs(html: &str) -> Vec<String> {
    if !html
        .as_bytes()
        .windows(4)
        .any(|w| w.eq_ignore_ascii_case(b"<img"))
    {
        return Vec::new();
    }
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

/// Returns `true` when an image is a web-only interactive bot control/action button
/// (e.g. Greptile "Retrigger" / "View in Greptile" / "Fix All in Claude Code",
/// Cursor "Fix in Cursor", "Deploy with Vercel", tracking pixels, etc.) rather than
/// a real screenshot, diagram, or informational severity/category badge (`P0`-`P3`, `Security`).
pub fn is_bot_action_image(alt: &str, url: &str) -> bool {
    let url_l = url.trim().to_ascii_lowercase();
    let alt_l = alt.trim().to_ascii_lowercase();

    // Never drop demo images or real GitHub user-uploaded attachments.
    if url_l.starts_with("demo:")
        || url_l.contains("user-attachments/assets/")
        || url_l.contains("private-user-images")
        || url_l.contains("github-production-user-asset")
    {
        return false;
    }

    let url_path = url_l.split(['?', '#']).next().unwrap_or(&url_l);
    let filename = url_path.rsplit('/').next().unwrap_or(url_path);

    // 1x1 tracking pixels & spacer beacons
    if matches!(
        filename,
        "spacer.gif" | "pixel.gif" | "1x1.gif" | "1x1.png" | "blank.gif"
    ) || url_l.contains("/track?")
        || url_l.contains("/beacon")
    {
        return true;
    }

    // Greptile action buttons (keep severity/category badges like p0/p1/p2/p3/security/performance/logic)
    if url_l.contains("greptile-static-assets") || url_l.contains("greptile.com") {
        let is_action = [
            "retrigger",
            "viewin",
            "fixall",
            "fixin",
            "fix-",
            "fix_",
            "openin",
            "claude",
            "cursor",
            "codex",
            "windsurf",
            "ask",
            "button",
            "thumbs",
            "feedback",
            "upvote",
            "downvote",
            "resolve",
            "dismiss",
            "copy",
        ]
        .iter()
        .any(|pat| filename.contains(pat));
        if is_action {
            return true;
        }
    }

    // Known bot / IDE / deploy button URL patterns
    if [
        "cursor.com/open-in-cursor",
        "cursor.com/fix-in-cursor",
        "cursor.com/assets/fix",
        "cursor.com/assets/open",
        "cursor.sh/open",
        "fix-in-cursor",
        "open-in-cursor",
        "fix-in-web",
        "open-in-web",
        "fix-in-claude",
        "fix-in-codex",
        "fix-in-windsurf",
        "vercel.com/button",
        "netlify.com/img/deploy/button",
        "render.com/images/deploy",
        "railway.app/button",
        "heroku.com/deploy/button",
        "stackblitz.com/img/open",
        "codesandbox.io/static/img/play",
        "gitpod.io/button",
        "colab.research.google.com/assets/colab-badge",
        "replit.com/badge",
    ]
    .iter()
    .any(|pat| url_l.contains(pat))
    {
        return true;
    }

    // Bot-host action buttons (CodeRabbit, Ellipsis, Graphite, Devin, Qodo/Codium, Sourcery)
    let is_bot_host = [
        "coderabbit.ai",
        "ellipsis.dev",
        "graphite.dev",
        "devin.ai",
        "qodo.ai",
        "codium.ai",
        "sourcery.ai",
        "anysphere",
    ]
    .iter()
    .any(|host| url_l.contains(host));
    if is_bot_host
        && [
            "button",
            "action",
            "retrigger",
            "fix",
            "open",
            "view",
            "ask",
            "thumbs",
            "feedback",
            "upvote",
            "downvote",
            "resolve",
            "dismiss",
            "merge",
            "copy",
        ]
        .iter()
        .any(|pat| filename.contains(pat))
    {
        return true;
    }

    // Interactive action button alt text (web-only CTA buttons)
    if matches!(
        alt_l.as_str(),
        "retrigger"
            | "re-trigger"
            | "rerun"
            | "re-run"
            | "retry"
            | "retry review"
            | "trigger review"
            | "add to pr"
            | "apply suggestion"
            | "apply fix"
            | "copy prompt"
            | "resolve"
            | "resolve thread"
            | "dismiss"
            | "dismiss finding"
            | "thumbs up"
            | "thumbs down"
            | "upvote"
            | "downvote"
            | "helpful"
            | "not helpful"
            | "give feedback"
            | "leave feedback"
            | "edit on github"
    ) {
        return true;
    }

    [
        "fix in ",
        "fix all ",
        "fix with ",
        "auto-fix ",
        "autofix ",
        "open in ",
        "view in ",
        "view on ",
        "edit in ",
        "launch in ",
        "try in ",
        "run in ",
        "chat in ",
        "deploy with ",
        "deploy to ",
        "ask greptile",
        "ask coderabbit",
        "ask cursor",
        "ask copilot",
        "ask devin",
        "ask claude",
        "ask codex",
        "ask ai",
    ]
    .iter()
    .any(|prefix| alt_l.starts_with(prefix))
}

/// Returns `true` when an anchor `href` wrapping an image points to a web-only bot action endpoint.
pub fn is_bot_action_href(href: &str) -> bool {
    let h = href.trim().to_ascii_lowercase();
    [
        "app.greptile.com/api/retrigger",
        "app.greptile.com/api/ide/",
        "app.greptile.com/ide/",
        "app.greptile.com/-/switch-tenant",
        "cursor.com/open?",
        "cursor.com/link/",
        "cursor.sh/open",
        "claude.ai/code",
        "claude.ai/new?",
        "chatgpt.com/codex",
        "windsurf.com/open",
        "codeium.com/open",
        "vercel.com/new/clone",
        "app.netlify.com/start/deploy",
        "app.ellipsis.dev/api/",
    ]
    .iter()
    .any(|pat| h.contains(pat))
}

/// Returns `true` for tiny inline status/severity/shield badges that should render inline in markdown
/// (unless stripped as a bot action) but should NOT clutter the `g` Image Gallery lightbox.
pub fn is_inline_badge_image(alt: &str, url: &str) -> bool {
    if is_bot_action_image(alt, url) {
        return true;
    }
    let url_l = url.trim().to_ascii_lowercase();
    let alt_l = alt.trim().to_ascii_lowercase();
    if url_l.starts_with("demo:")
        || url_l.contains("user-attachments/assets/")
        || url_l.contains("private-user-images")
        || url_l.contains("github-production-user-asset")
    {
        return false;
    }
    if (url_l.contains("greptile-static-assets") && url_l.contains("/badges/"))
        || url_l.contains("img.shields.io/")
        || url_l.contains("badgen.net/")
        || url_l.contains("badgen.org/")
        || (url_l.contains("codecov.io/") && url_l.contains("badge"))
        || (url_l.contains("/workflows/") && url_l.contains("badge.svg"))
    {
        return true;
    }
    let url_path = url_l.split(['?', '#']).next().unwrap_or(&url_l);
    url_path.ends_with(".svg")
        && matches!(
            alt_l.as_str(),
            "p0" | "p1" | "p2" | "p3" | "p4" | "security" | "performance" | "logic" | "style" | "bug"
        )
}

#[derive(Clone, Debug)]
pub struct ImageJob {
    pub key: String,
    pub download_url: String,
    pub alt: String,
}

/// Collects every image referenced anywhere in `detail`, pairing markdown URLs with signed `bodyHTML` URLs.
pub fn collect_detail_images(detail: &PrDetail) -> Vec<ImageJob> {
    let is_dark = crate::theme::current_theme().is_dark;
    let mut jobs = Vec::new();
    let mut push_from = |body: &str, html: &str| {
        let resolved = resolve_picture_tags(&clean_body(body), is_dark);
        let refs = find_images(&resolved);
        let srcs = html_image_srcs(html);
        for (i, r) in refs.iter().enumerate() {
            let clean_url = r.url.replace("&amp;", "&");
            if is_bot_action_image(&r.alt, &clean_url) {
                continue;
            }
            let dl = if srcs.len() == refs.len() {
                // Only use bodyHTML src when it points to the same asset (e.g. GitHub signed attachment)
                // rather than overriding a theme-picked dark SVG badge with the light fallback!
                if clean_url.contains("user-attachments")
                    || clean_url.contains("github.com")
                    || srcs[i].contains("private-user-images")
                {
                    srcs[i].clone()
                } else {
                    clean_url.clone()
                }
            } else if let Some(uuid) = clean_url
                .split("user-attachments/assets/")
                .nth(1)
                .and_then(|s| s.split(['?', '#', '/']).next())
                .filter(|s| !s.is_empty())
            {
                srcs.iter()
                    .find(|s| s.contains(uuid))
                    .cloned()
                    .unwrap_or_else(|| clean_url.clone())
            } else {
                clean_url.clone()
            };
            jobs.push(ImageJob {
                key: clean_url,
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

/// Resolves consistent `(base_ref, head_ref)` git refs for fetching diff file sizes & images.
pub fn resolve_diff_refs(pr: &PR, detail: Option<&PrDetail>) -> (String, String) {
    let base_ref = detail
        .map(|d| d.base_ref_name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "main".to_string());
    let head_ref = detail
        .map(|d| d.head_ref_oid.clone())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            if !pr.head_ref_oid.is_empty() {
                Some(pr.head_ref_oid.clone())
            } else {
                None
            }
        })
        .or_else(|| {
            detail
                .map(|d| d.head_ref_name.clone())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| pr.head_ref_name.clone());
    (base_ref, head_ref)
}

/// Returns true if a file path has an image extension supported by the built-in decoder (`image` + `resvg`).
pub fn is_previewable_image_path(path: &str) -> bool {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg")
}

/// Resolves `(before_url, after_url)` for a diff file if it is a previewable image.
pub fn diff_file_image_urls(
    pr: &PR,
    base_ref: &str,
    head_ref: &str,
    f: &DiffFile,
    demo_mode: bool,
) -> (Option<String>, Option<String>) {
    let path = f.path();
    if !is_previewable_image_path(path) && !is_previewable_image_path(&f.old_path) {
        return (None, None);
    }

    if demo_mode {
        let stem = std::path::Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if demo::demo_image_bytes(stem).is_some() {
            let demo_url = format!("demo:{stem}");
            return match f.status.as_str() {
                "added" => (None, Some(demo_url)),
                "deleted" => (Some(demo_url), None),
                _ => (Some(demo_url.clone()), Some(demo_url)),
            };
        }
        return (None, None);
    }

    let owner = &pr.repository.owner.login;
    let repo = &pr.repository.name;
    if owner.is_empty() || repo.is_empty() {
        return (None, None);
    }

    let before = if f.status != "added" && !base_ref.is_empty() {
        let p = if !f.old_path.is_empty() {
            f.old_path.as_str()
        } else {
            f.new_path.as_str()
        };
        if !p.is_empty() && is_previewable_image_path(p) {
            Some(github::raw_repo_file_url(owner, repo, base_ref, p))
        } else {
            None
        }
    } else {
        None
    };

    let after = if f.status != "deleted" && !head_ref.is_empty() {
        let p = if !f.new_path.is_empty() {
            f.new_path.as_str()
        } else {
            f.old_path.as_str()
        };
        if !p.is_empty() && is_previewable_image_path(p) {
            Some(github::raw_repo_file_url(owner, repo, head_ref, p))
        } else {
            None
        }
    } else {
        None
    };

    (before, after)
}

/// Collects image download jobs for all previewable image files in a PR diff.
pub fn collect_diff_image_jobs(
    pr: &PR,
    base_ref: &str,
    head_ref: &str,
    files: &[DiffFile],
    demo_mode: bool,
) -> Vec<ImageJob> {
    let mut jobs = Vec::new();
    for f in files {
        let (before, after) = diff_file_image_urls(pr, base_ref, head_ref, f, demo_mode);
        let path = f.path();
        if let Some(url) = before {
            let alt = if after.is_some() {
                format!("{path} (Before)")
            } else {
                format!("{path} (Deleted)")
            };
            jobs.push(ImageJob {
                key: url.clone(),
                download_url: url,
                alt,
            });
        }
        if let Some(url) = after {
            let alt = if f.status == "added" {
                format!("{path} (Added)")
            } else {
                format!("{path} (After)")
            };
            jobs.push(ImageJob {
                key: url.clone(),
                download_url: url,
                alt,
            });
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
/// Writes remote downloads to disk ONLY after decoding succeeds so corrupt/broken responses are never cached.
pub fn load_render_image(key: &str, download_url: &str) -> Result<LoadedImage> {
    if let Some(name) = download_url
        .strip_prefix("demo:")
        .or_else(|| key.strip_prefix("demo:"))
    {
        let bytes = demo::demo_image_bytes(name)
            .ok_or_else(|| anyhow!("unknown demo image {name:?}"))?;
        return decode_to_render_image(bytes);
    }

    let path = image_cache_path(key);
    if let Ok(cached) = fs::read(&path) {
        if let Ok(loaded) = decode_to_render_image(&cached) {
            return Ok(loaded);
        }
        // Evict corrupted disk cache file and re-fetch cleanly.
        let _ = fs::remove_file(&path);
    }

    let fetched = github::download_image(download_url)?;
    let loaded = decode_to_render_image(&fetched)?;
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&path, &fetched);
    Ok(loaded)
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
    for px in bgra.chunks_exact_mut(4) {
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
    for px in rgba.chunks_exact_mut(4) {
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
    fn test_bot_action_image_filtering() {
        // Greptile interactive action buttons -> ignored
        assert!(is_bot_action_image(
            "Retrigger",
            "https://greptile-static-assets.s3.amazonaws.com/badges/RetriggerDark.svg?v=2"
        ));
        assert!(is_bot_action_image(
            "View in Greptile",
            "https://greptile-static-assets.s3.amazonaws.com/badges/ViewInGreptileDark.svg?v=2"
        ));
        assert!(is_bot_action_image(
            "Fix All in Claude Code",
            "https://greptile-static-assets.s3.amazonaws.com/badges/FixAllInClaudeDark.svg?v=7"
        ));
        // Cursor / Vercel / generic bot buttons -> ignored
        assert!(is_bot_action_image(
            "Fix in Cursor",
            "https://cursor.com/open-in-cursor.svg"
        ));
        assert!(is_bot_action_image(
            "Deploy with Vercel",
            "https://vercel.com/button"
        ));
        assert!(is_bot_action_href(
            "https://app.greptile.com/api/retrigger?id=123"
        ));
        assert!(is_bot_action_href(
            "https://app.greptile.com/ide/claude-code?prompt=foo"
        ));
        assert!(is_bot_action_href("https://cursor.com/open?data=abc"));

        // Informational severity/category badges -> kept inline, excluded from gallery
        assert!(!is_bot_action_image(
            "P1",
            "https://greptile-static-assets.s3.amazonaws.com/badges/p1.svg?v=9"
        ));
        assert!(!is_bot_action_image(
            "P2",
            "https://greptile-static-assets.s3.amazonaws.com/badges/p2.svg?v=9"
        ));
        assert!(!is_bot_action_image(
            "Security",
            "https://greptile-static-assets.s3.amazonaws.com/badges/Security.svg?v=2"
        ));
        assert!(is_inline_badge_image(
            "P1",
            "https://greptile-static-assets.s3.amazonaws.com/badges/p1.svg?v=9"
        ));

        // Real screenshots & demo images -> always kept inline AND in gallery
        assert!(!is_bot_action_image(
            "Open in app screenshot",
            "https://github.com/user-attachments/assets/1234-5678"
        ));
        assert!(!is_inline_badge_image(
            "Open in app screenshot",
            "https://github.com/user-attachments/assets/1234-5678"
        ));
        assert!(!is_bot_action_image("chart", "demo:memory"));
        assert!(!is_inline_badge_image("chart", "demo:memory"));
    }

    #[test]
    fn test_diff_image_detection_and_urls() {
        assert!(is_previewable_image_path("assets/hero.png"));
        assert!(is_previewable_image_path("icon/Hand.SVG"));
        assert!(is_previewable_image_path("shots/a.webp"));
        assert!(!is_previewable_image_path("assets/Assets.car"));
        assert!(!is_previewable_image_path("video/clip.mp4"));

        let mut pr = PR::default();
        pr.repository.owner.login = "acme".into();
        pr.repository.name = "app".into();

        let added = DiffFile {
            new_path: "shots/my image.png".into(),
            status: "added".into(),
            binary: true,
            ..Default::default()
        };
        let (b, a) = diff_file_image_urls(&pr, "main", "abc123", &added, false);
        assert!(b.is_none());
        assert_eq!(
            a.as_deref(),
            Some("https://api.github.com/repos/acme/app/contents/shots/my%20image.png?ref=abc123")
        );

        let modified = DiffFile {
            old_path: "assets/logo.png".into(),
            new_path: "assets/logo.png".into(),
            status: "modified".into(),
            binary: true,
            ..Default::default()
        };
        let (b, a) = diff_file_image_urls(&pr, "main", "feat/ui", &modified, false);
        assert_eq!(
            b.as_deref(),
            Some("https://api.github.com/repos/acme/app/contents/assets/logo.png?ref=main")
        );
        assert_eq!(
            a.as_deref(),
            Some("https://api.github.com/repos/acme/app/contents/assets/logo.png?ref=feat%2Fui")
        );

        let deleted = DiffFile {
            old_path: "old/banner.jpg".into(),
            status: "deleted".into(),
            binary: true,
            ..Default::default()
        };
        let (b, a) = diff_file_image_urls(&pr, "main", "abc123", &deleted, false);
        assert!(b.is_some());
        assert!(a.is_none());
    }

    #[test]
    fn test_svg_clamp_preserves_aspect_ratio() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="200"><rect width="1600" height="200" fill="red"/></svg>"#;
        let loaded = decode_to_render_image(svg).expect("wide svg decodes");
        assert_eq!(loaded.width, MAX_DECODE_DIM);
        assert_eq!(loaded.height, 160);
    }
}
