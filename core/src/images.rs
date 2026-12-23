//! Inline image extraction and disk caching (`~/.cache/sup/img`). Decoding for display lives in each app.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use anyhow::{Result, anyhow};
use sha1::{Digest, Sha1};

use crate::demo;
use crate::diffparse::DiffFile;
use crate::github::{self, cache_dir};
use crate::htmlscan::{self as scan, Rewrite};
use crate::model::{PR, PrDetail};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageRef {
    pub start: usize,
    pub end: usize,
    pub url: String,
    pub alt: String,
    pub width: Option<u32>,
}

/// Resolves `<picture><source ...><img ...></picture>` blocks into a single `<img ...>` tag
/// choosing the dark or light `srcset` matching `is_dark`.
pub fn resolve_picture_tags(body: &str, is_dark: bool) -> String {
    resolve_pictures(body.into(), is_dark).into_owned()
}

/// [`resolve_picture_tags`], copying only when there is a `<picture>` to replace.
pub fn resolve_pictures(body: Cow<'_, str>, is_dark: bool) -> Cow<'_, str> {
    if !body.contains("<picture") && !body.contains("<PICTURE") {
        return body;
    }
    let mut rw = Rewrite::default();
    let mut at = 0;
    while let Some(e) = scan::find_element(body.as_bytes(), at, &["picture"]) {
        let out = rw.replace(&body, e.start, e.end);
        push_picture_img(out, &body[e.body..e.close], is_dark);
        at = e.end;
    }
    rw.finish(body)
}

/// Appends the `<img>` one `<picture>`'s content resolves to, if any.
fn push_picture_img(out: &mut String, inner: &str, is_dark: bool) {
    let b = inner.as_bytes();
    let scheme = if is_dark { "dark" } else { "light" };
    let mut chosen: Option<String> = None;
    let mut at = 0;
    while let Some(t) = scan::find_tag(b, at, &["source"], false) {
        at = t.end;
        if media_matches(b, t.start, t.end, scheme)
            && let Some((from, to)) = scan::attr(b, t.start, t.end, "srcset", false)
        {
            let url = inner[from..to]
                .split(',')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .next()
                .unwrap_or("")
                .replace("&amp;", "&");
            if !url.is_empty() {
                chosen = Some(url);
                break;
            }
        }
    }
    let (mut alt, mut width, mut src) = ("", None, None);
    if let Some(t) = scan::find_tag(b, 0, &["img"], false) {
        let value = |(from, to): (usize, usize)| &inner[from..to];
        alt = scan::attr(b, t.start, t.end, "alt", true).map_or("", value);
        width = scan::width_attr(b, t.start, t.end).map(value);
        src = scan::attr(b, t.start, t.end, "src", false).map(value);
    }
    let Some(url) = chosen.or_else(|| src.map(|s| s.replace("&amp;", "&"))) else {
        return;
    };
    let _ = match width {
        Some(w) => write!(out, r#"<img alt="{alt}" width="{w}" src="{url}">"#),
        None => write!(out, r#"<img alt="{alt}" src="{url}">"#),
    };
}

/// `prefers-color-scheme\s*:\s*<scheme>` inside `from..to`, ignoring case.
fn media_matches(b: &[u8], from: usize, to: usize, scheme: &str) -> bool {
    const KEY: &str = "prefers-color-scheme";
    (from..to.saturating_sub(KEY.len())).any(|i| {
        if !scan::at_fold(b, i, KEY) {
            return false;
        }
        let j = scan::skip_space(b, i + KEY.len());
        j < to && b[j] == b':' && scan::at_fold(&b[..to], scan::skip_space(b, j + 1), scheme)
    })
}

/// Normalizes newlines, drops HTML comments and trims.
pub fn clean_body(s: &str) -> String {
    clean(s).into_owned()
}

/// [`clean_body`], borrowing the input when trimming is all it needs.
pub fn clean(s: &str) -> Cow<'_, str> {
    let has_cr = s.contains('\r');
    let has_comment = s.contains("<!--");
    if !has_cr && !has_comment {
        return Cow::Borrowed(s.trim());
    }
    let mut text = if has_cr {
        Cow::Owned(s.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(s)
    };
    if has_comment {
        let mut rw = Rewrite::default();
        let mut at = 0;
        while let Some(start) = scan::find_fold(text.as_bytes(), at, "<!--") {
            let Some(len) = text[start + 4..].find("-->") else {
                break;
            };
            at = start + 4 + len + 3;
            rw.replace(&text, start, at);
        }
        text = rw.finish(text);
    }
    Cow::Owned(text.trim().to_string())
}

fn has_img_tag(b: &[u8]) -> bool {
    scan::find_fold(b, 0, "<img").is_some()
}

pub fn find_images(body: &str) -> Vec<ImageRef> {
    let b = body.as_bytes();
    let mut refs = Vec::new();
    let mut from = 0;
    let mut seen = scan::MdScan::default();
    while let Some(at) = b.get(from..).and_then(|rest| memchr::memchr(b'!', rest)) {
        let start = from + at;
        match scan::md_image_at(b, start, &mut seen) {
            Some((alt_end, d)) => {
                refs.push(ImageRef {
                    start,
                    end: d.end,
                    url: body[d.url..d.url_end].to_string(),
                    alt: body[start + 2..alt_end].to_string(),
                    width: None,
                });
                from = d.end;
            }
            None => from = start + 1,
        }
    }
    let mut at = 0;
    while let Some(t) = scan::find_tag(b, at, &["img"], false) {
        at = t.end;
        let value = |(from, to): (usize, usize)| &body[from..to];
        let Some(src) = scan::attr(b, t.start, t.end, "src", false).map(value) else {
            continue;
        };
        let alt = scan::attr(b, t.start, t.end, "alt", true).map_or("", value);
        let width = scan::width_attr(b, t.start, t.end).and_then(|r| value(r).parse().ok());
        refs.push(ImageRef {
            start: t.start,
            end: t.end,
            url: src.to_string(),
            alt: alt.to_string(),
            width,
        });
    }
    if refs.len() > 1 {
        refs.sort_by_key(|r| r.start);
    }
    refs
}

/// Lists non-emoji `<img src>` URLs from GitHub's `bodyHTML` (signed URLs for private repos).
pub fn html_image_srcs(html: &str) -> Vec<String> {
    let b = html.as_bytes();
    let mut out = Vec::new();
    if !has_img_tag(b) {
        return out;
    }
    let mut at = 0;
    while let Some(t) = scan::find_tag(b, at, &["img"], false) {
        at = t.end;
        if scan::has_emoji_class(b, t.start, t.end) {
            continue;
        }
        if let Some((from, to)) = scan::attr(b, t.start, t.end, "src", false) {
            out.push(html[from..to].replace("&amp;", "&"));
        }
    }
    out
}

/// A set of hashed byte pairs.
type Pairs = [u64; 4];

const fn pairs(s: &[u8]) -> Pairs {
    let mut set = [0u64; 4];
    let mut i = 1;
    while i < s.len() {
        let h = (s[i - 1] as usize * 31 + s[i] as usize) & 255;
        set[h / 64] |= 1 << (h % 64);
        i += 1;
    }
    set
}

/// Needles with their pairs, worked out at compile time.
macro_rules! needles {
    ($($n:literal),* $(,)?) => {
        const { &[$(($n, pairs($n.as_bytes()))),*] }
    };
}

/// Whether `hay` holds any needle. `have` covers `hay`'s pairs (or a superset's).
fn contains_any(hay: &str, have: &Pairs, needles: &[(&str, Pairs)]) -> bool {
    needles.iter().any(|(needle, want)| {
        want.iter().zip(have).all(|(w, h)| w & !h == 0) && hay.contains(needle)
    })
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

    // Which byte pairs the URL holds: most needles are ruled out without a search.
    let have = pairs(url_l.as_bytes());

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
        let is_action = contains_any(
            filename,
            &have,
            needles![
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
            ],
        );
        if is_action {
            return true;
        }
    }

    // Known bot / IDE / deploy button URL patterns
    if contains_any(
        &url_l,
        &have,
        needles![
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
        ],
    ) {
        return true;
    }

    // Bot-host action buttons (CodeRabbit, Ellipsis, Graphite, Devin, Qodo/Codium, Sourcery)
    let is_bot_host = contains_any(
        &url_l,
        &have,
        needles![
            "coderabbit.ai",
            "ellipsis.dev",
            "graphite.dev",
            "devin.ai",
            "qodo.ai",
            "codium.ai",
            "sourcery.ai",
            "anysphere",
        ],
    );
    if is_bot_host
        && contains_any(
            filename,
            &have,
            needles![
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
            ],
        )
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
    let have = pairs(h.as_bytes());
    contains_any(
        &h,
        &have,
        needles![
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
        ],
    )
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
            "p0" | "p1"
                | "p2"
                | "p3"
                | "p4"
                | "security"
                | "performance"
                | "logic"
                | "style"
                | "bug"
        )
}

#[derive(Clone, Debug)]
pub struct ImageJob {
    pub key: String,
    pub download_url: String,
    pub alt: String,
}

/// Collects every image referenced anywhere in `detail`, pairing markdown URLs with signed `bodyHTML` URLs.
pub fn collect_detail_images(detail: &PrDetail, is_dark: bool) -> Vec<ImageJob> {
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
    matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg"
    )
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

/// Loads an image (embedded demo bytes, disk cache, or remote download) and hands the bytes to `decode`.
/// A download is written to disk only after it decodes, so a broken reply is never cached.
pub fn load_image<T>(
    key: &str,
    download_url: &str,
    decode: impl Fn(&[u8]) -> Result<T>,
) -> Result<T> {
    if let Some(name) = download_url
        .strip_prefix("demo:")
        .or_else(|| key.strip_prefix("demo:"))
    {
        let bytes =
            demo::demo_image_bytes(name).ok_or_else(|| anyhow!("unknown demo image {name:?}"))?;
        return decode(bytes);
    }

    let path = image_cache_path(key);
    if let Ok(cached) = fs::read(&path) {
        if let Ok(loaded) = decode(&cached) {
            return Ok(loaded);
        }
        // Evict corrupted disk cache file and re-fetch cleanly.
        let _ = fs::remove_file(&path);
    }

    let fetched = github::download_image(download_url)?;
    let loaded = decode(&fetched)?;
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&path, &fetched);
    Ok(loaded)
}

#[cfg(test)]
mod tests {
    #[test]
    fn pair_filter_agrees_with_plain_search() {
        let list: &[(&str, super::Pairs)] = needles!["fix-", "button", "a", "claude.ai/code", "ab"];
        let atoms = [
            "a",
            "b",
            "f",
            "i",
            "x",
            "-",
            "button",
            "claude.ai/",
            "code",
            "é",
            "/",
        ];
        let mut seed = 3u64;
        for len in (0..12).cycle().take(20_000) {
            let hay: String = (0..len)
                .map(|_| {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    atoms[(seed >> 33) as usize % atoms.len()]
                })
                .collect();
            let have = super::pairs(hay.as_bytes());
            for one in list {
                let got = super::contains_any(&hay, &have, std::slice::from_ref(one));
                assert_eq!(got, hay.contains(one.0), "{hay:?} {}", one.0);
            }
        }
    }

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
}
