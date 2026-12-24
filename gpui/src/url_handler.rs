//! `sup://` deep-link parsing, cold/warm launch URL dispatch, browser-bypass parameter
//! injection (`?sup_web=1`), and legacy default-browser restoration for users upgrading
//! from older builds that registered `http`/`https`.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use crate::github::cache_dir;
use crate::model::{Owner, PR, Pull, Repository};
use crate::ui::pr_view::PrTab;

pub const SUP_BUNDLE_ID: &str = "com.superultra.sup";
pub const BROWSER_EXTENSION_URL: &str = "https://github.com/superultrainc/sup/tree/main/extension";

#[derive(Clone, Debug, PartialEq)]
pub enum GithubLink {
    Pr { pr: PR, tab: PrTab },
    PrList { repo_filter: Option<String> },
}

/// Parses a `sup://` deep link or GitHub PR URL into a `GithubLink` that Sup handles natively.
/// Supported forms:
/// - `sup://github.com/<owner>/<repo>/pull/<n>[/files|/changes|/commits|/checks]`
/// - `sup://<owner>/<repo>/pull/<n>[/files|/changes|/commits|/checks]`
/// - `sup://open?url=<percent-encoded github url>`
/// - `https://github.com/<owner>/<repo>/pull/<n>[/files|/changes|/commits|/checks]`
pub fn parse_github_link(raw_url: &str) -> Option<GithubLink> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Handle `sup://open?url=...` before stripping query params.
    if let Some(rest) = strip_scheme_ci(trimmed, "sup://")
        && let Some((head, query_and_frag)) = rest.split_once('?')
        && head.trim_end_matches('/').eq_ignore_ascii_case("open")
    {
        let query = query_and_frag.split('#').next().unwrap_or(query_and_frag);
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && k.eq_ignore_ascii_case("url")
            {
                let decoded = percent_decode(v);
                return parse_github_link(&decoded);
            }
        }
        return None;
    }

    // Strip query string and #fragment
    let without_frag = trimmed.split('#').next().unwrap_or(trimmed);
    let clean = without_frag
        .split('?')
        .next()
        .unwrap_or(without_frag)
        .trim_end_matches('/');

    // Custom `sup://` scheme (e.g. `sup://owner/repo/pull/123` or `sup://github.com/owner/repo/pull/123`)
    if let Some(rest) = strip_scheme_ci(clean, "sup://") {
        let rest = rest
            .strip_prefix("github.com/")
            .or_else(|| rest.strip_prefix("www.github.com/"))
            .unwrap_or(rest);
        return parse_github_path(rest);
    }

    // Standard `http://` or `https://` GitHub URL
    let after_scheme =
        strip_scheme_ci(clean, "https://").or_else(|| strip_scheme_ci(clean, "http://"))?;

    let (host, path) = match after_scheme.split_once('/') {
        Some((h, p)) => (h, p),
        None => return None,
    };

    let host_l = host.to_ascii_lowercase();
    if host_l != "github.com" && host_l != "www.github.com" {
        return None;
    }

    parse_github_path(path)
}

/// Appends `sup_web=1` to GitHub PR URLs opened *from* Sup so the browser extension
/// leaves them in the browser instead of bouncing them right back to `sup://`.
pub fn with_browser_bypass(url: &str) -> String {
    if parse_github_link(url).is_none() || url.contains("sup_web=1") {
        return url.to_string();
    }
    let (before_frag, frag) = match url.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (url, None),
    };
    let sep = if before_frag.contains('?') { '&' } else { '?' };
    match frag {
        Some(f) => format!("{before_frag}{sep}sup_web=1#{f}"),
        None => format!("{before_frag}{sep}sup_web=1"),
    }
}

fn strip_scheme_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_github_path(path: &str) -> Option<GithubLink> {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }

    // `https://github.com/pulls` (or `/pulls/assigned`, `/pulls/review-requested`, etc.)
    if parts[0].eq_ignore_ascii_case("pulls") {
        return Some(GithubLink::PrList { repo_filter: None });
    }

    if parts.len() < 3 {
        return None;
    }

    let owner = parts[0];
    let repo = parts[1];
    // Reject reserved top-level GitHub paths that aren't user/org repos
    if matches!(
        owner.to_ascii_lowercase().as_str(),
        "settings"
            | "notifications"
            | "explore"
            | "marketplace"
            | "sponsors"
            | "orgs"
            | "enterprises"
            | "login"
            | "signup"
            | "sessions"
            | "features"
            | "pricing"
            | "topics"
            | "collections"
            | "search"
    ) {
        return None;
    }

    // `https://github.com/<owner>/<repo>/pulls`
    if parts.len() == 3 && parts[2].eq_ignore_ascii_case("pulls") {
        return Some(GithubLink::PrList {
            repo_filter: Some(repo.to_string()),
        });
    }

    // `https://github.com/<owner>/<repo>/pull/<number>[/files|/changes|/commits|/checks]`
    if parts.len() >= 4 && parts[2].eq_ignore_ascii_case("pull") {
        let num = parts[3].parse::<i64>().ok()?;
        if num <= 0 {
            return None;
        }
        let tab = match parts.get(4).map(|s| s.to_ascii_lowercase()).as_deref() {
            None => PrTab::Conversation,
            Some("files") | Some("changes") => PrTab::Files,
            Some("commits") => PrTab::Commits,
            Some("checks") => PrTab::Checks,
            // Subpaths like `/pull/123/edit` or `/pull/123/conflicts` belong in the browser
            Some(_) => return None,
        };
        let pr = PR::from(Pull {
            number: num,
            repository: Repository {
                name: repo.to_string(),
                owner: Owner {
                    login: owner.to_string(),
                },
            },
            ..Default::default()
        });
        return Some(GithubLink::Pr { pr, tab });
    }

    None
}

// ---------------------------------------------------------------------------
// Pending cold-launch URL queue
// ---------------------------------------------------------------------------

fn pending_links_lock() -> &'static Mutex<Vec<GithubLink>> {
    static LOCK: OnceLock<Mutex<Vec<GithubLink>>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn push_pending_links(links: Vec<GithubLink>) {
    if let Ok(mut guard) = pending_links_lock().lock() {
        guard.extend(links);
    }
}

pub fn take_pending_links() -> Vec<GithubLink> {
    if let Ok(mut guard) = pending_links_lock().lock() {
        std::mem::take(&mut *guard)
    } else {
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// Browser launching + legacy default-browser restoration
// ---------------------------------------------------------------------------

fn browser_pref_path() -> PathBuf {
    cache_dir().join("browser-bundle-id")
}

fn load_saved_browser_id() -> Option<String> {
    fs::read_to_string(browser_pref_path())
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(SUP_BUNDLE_ID))
}

pub fn is_sup_default_browser() -> bool {
    current_system_https_handler_bundle_id()
        .is_some_and(|id| id.eq_ignore_ascii_case(SUP_BUNDLE_ID))
}

const KNOWN_BROWSERS: &[(&str, &str)] = &[
    ("net.imput.helium", "Helium"),
    ("company.thebrowser.dia", "Dia"),
    ("company.thebrowser.Browser", "Arc"),
    ("com.google.Chrome", "Google Chrome"),
    ("com.apple.Safari", "Safari"),
    ("com.brave.Browser", "Brave"),
    ("org.mozilla.firefox", "Firefox"),
    ("app.zen-browser.zen", "Zen"),
    ("com.kagi.kagimacOS", "Orion"),
    ("com.perplexity.comet", "Comet"),
    ("com.microsoft.edgemac", "Microsoft Edge"),
    ("com.vivaldi.Vivaldi", "Vivaldi"),
];

pub fn browser_display_name(bundle_id: &str) -> String {
    if let Some((_, name)) = KNOWN_BROWSERS
        .iter()
        .find(|(id, _)| id.eq_ignore_ascii_case(bundle_id))
    {
        return (*name).to_string();
    }
    #[cfg(target_os = "macos")]
    if let Some(name) = app_name_for_bundle_id(bundle_id) {
        return name;
    }
    bundle_id
        .rsplit('.')
        .next()
        .unwrap_or(bundle_id)
        .to_string()
}

/// Returns the bundle ID of a real browser (never Sup), used only if Sup is still
/// set as the system default browser from an older build.
pub fn fallback_browser_bundle_id() -> String {
    if let Some(saved) = load_saved_browser_id()
        && is_bundle_installed(&saved)
    {
        return saved;
    }
    if let Some(cur) = current_system_https_handler_bundle_id()
        && !cur.eq_ignore_ascii_case(SUP_BUNDLE_ID)
    {
        return cur;
    }
    for (id, _) in KNOWN_BROWSERS {
        if is_bundle_installed(id) {
            return (*id).to_string();
        }
    }
    "com.apple.Safari".to_string()
}

pub fn fallback_browser_name() -> String {
    browser_display_name(&fallback_browser_bundle_id())
}

/// Opens `url` in the user's browser, adding `?sup_web=1` to GitHub PR URLs so the
/// browser extension leaves them in the browser rather than bouncing back into Sup.
pub fn open_url_in_browser(url: &str, background: bool) {
    let target = with_browser_bypass(url);
    let mut cmd = Command::new("open");
    if background {
        cmd.arg("-g");
    }
    if is_sup_default_browser() {
        let browser_id = fallback_browser_bundle_id();
        cmd.args(["-b", &browser_id, &target]);
    } else {
        cmd.arg(&target);
    }
    let _ = cmd.spawn();
}

/// Restores the user's saved real browser as the macOS default `http`/`https` handler
/// for users upgrading from older Sup builds that registered `http`/`https`.
pub fn request_restore_default_browser() -> Result<String, String> {
    let browser_id = fallback_browser_bundle_id();
    let name = browser_display_name(&browser_id);
    #[cfg(target_os = "macos")]
    {
        let app_url = app_url_for_bundle_id(&browser_id)
            .ok_or_else(|| format!("Could not find {name} ({browser_id})"))?;
        set_default_handler_for_scheme(&app_url, "http");
        Ok(name)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = name;
        Err("Only supported on macOS".to_string())
    }
}

// ---------------------------------------------------------------------------
// Bundled browser extension installer
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserExtensionTarget {
    pub bundle_id: String,
    pub name: String,
    pub extensions_url: &'static str,
    pub is_firefox: bool,
    pub is_safari: bool,
}

/// Chrome Web Store item ID, assigned on first upload. Until it is set, the modal walks through Load unpacked.
const CHROME_STORE_ID: Option<&str> = None;

impl BrowserExtensionTarget {
    pub fn store_url(&self) -> Option<String> {
        if self.is_firefox || self.is_safari {
            return None;
        }
        CHROME_STORE_ID.map(|id| format!("https://chromewebstore.google.com/detail/{id}"))
    }
}

/// True until the setup modal has run once: opening it copies the extension here.
pub fn link_setup_unseen() -> bool {
    !extension_install_dir().join("manifest.json").is_file()
}

pub fn extensions_url_for_browser(bundle_id: &str) -> (&'static str, bool, bool) {
    match bundle_id.to_ascii_lowercase().as_str() {
        "org.mozilla.firefox" | "app.zen-browser.zen" => {
            ("about:debugging#/runtime/this-firefox", true, false)
        }
        "com.apple.safari" => ("chrome://extensions", false, true),
        "com.brave.browser" => ("brave://extensions", false, false),
        "company.thebrowser.browser" => ("arc://extensions", false, false),
        "com.microsoft.edgemac" => ("edge://extensions", false, false),
        "com.vivaldi.vivaldi" => ("vivaldi://extensions", false, false),
        _ => ("chrome://extensions", false, false),
    }
}

pub fn detect_extension_browser() -> BrowserExtensionTarget {
    let bundle_id = current_system_https_handler_bundle_id()
        .filter(|id| !id.eq_ignore_ascii_case(SUP_BUNDLE_ID))
        .unwrap_or_else(fallback_browser_bundle_id);
    let name = browser_display_name(&bundle_id);
    let (extensions_url, is_firefox, is_safari) = extensions_url_for_browser(&bundle_id);
    BrowserExtensionTarget {
        bundle_id,
        name,
        extensions_url,
        is_firefox,
        is_safari,
    }
}

pub fn extension_install_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Library")
        .join("Application Support")
        .join("Sup")
        .join("extension")
}

fn bundled_extension_source_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::NSBundle;
        if let Some(res) = NSBundle::mainBundle().resourcePath() {
            let candidate = PathBuf::from(res.to_string()).join("extension");
            if candidate.join("manifest.json").is_file() {
                return Some(candidate);
            }
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("../Resources/extension");
        if sibling.join("manifest.json").is_file() {
            return Some(sibling);
        }
    }
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(|p| p.join("extension"));
    dev.filter(|p| p.join("manifest.json").is_file())
}

fn copy_extension_dir(src: &std::path::Path, dst: &std::path::Path) -> Result<(), String> {
    const FILES: &[&str] = &[
        "manifest.json",
        "background.js",
        "content.js",
        "lib.js",
        "redirect.html",
        "redirect.js",
        "popup.html",
        "popup.css",
        "popup.js",
    ];
    const ICONS: &[&str] = &["icon-16.png", "icon-32.png", "icon-48.png", "icon-128.png"];

    fs::create_dir_all(dst.join("icons"))
        .map_err(|e| format!("Could not create extension directory: {e}"))?;
    for name in FILES {
        let from = src.join(name);
        if from.is_file() {
            fs::copy(&from, dst.join(name)).map_err(|e| format!("Could not copy {name}: {e}"))?;
        }
    }
    for icon in ICONS {
        let from = src.join("icons").join(icon);
        if from.is_file() {
            fs::copy(&from, dst.join("icons").join(icon))
                .map_err(|e| format!("Could not copy icons/{icon}: {e}"))?;
        }
    }
    Ok(())
}

/// Installs (or refreshes) the bundled Sup browser extension into
/// `~/Library/Application Support/Sup/extension` so users can drag it into their browser.
pub fn install_bundled_extension() -> Result<PathBuf, String> {
    let dst = extension_install_dir();
    if let Some(src) = bundled_extension_source_dir() {
        copy_extension_dir(&src, &dst)?;
        return Ok(dst);
    }
    if dst.join("manifest.json").is_file() {
        return Ok(dst);
    }
    Err("Bundled extension files not found in Sup.app".to_string())
}

pub fn reveal_in_finder(path: &std::path::Path) {
    let _ = Command::new("open").arg("-R").arg(path).spawn();
}

pub fn open_browser_app(bundle_id: &str) {
    let _ = Command::new("open").args(["-b", bundle_id]).spawn();
}

/// Opens `url` unchanged (no `sup_web=1`), so the extension can redirect a PR link.
pub fn open_url_in_app(bundle_id: &str, url: &str) {
    let _ = Command::new("open").args(["-b", bundle_id, url]).spawn();
}

fn current_system_https_handler_bundle_id() -> Option<String> {
    handler_bundle_id("https://example.com")
}

/// The app macOS opens `url` with.
#[cfg(target_os = "macos")]
pub fn handler_bundle_id(url: &str) -> Option<String> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSBundle, NSString, NSURL};

    let url_str = NSString::from_str(url);
    let url = NSURL::URLWithString(&url_str)?;
    let ws = NSWorkspace::sharedWorkspace();
    let app_url = ws.URLForApplicationToOpenURL(&url)?;
    let bundle = NSBundle::bundleWithURL(&app_url)?;
    bundle.bundleIdentifier().map(|s| s.to_string())
}

#[cfg(not(target_os = "macos"))]
pub fn handler_bundle_id(_url: &str) -> Option<String> {
    None
}

#[cfg(target_os = "macos")]
fn app_url_for_bundle_id(bundle_id: &str) -> Option<objc2::rc::Retained<objc2_foundation::NSURL>> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;

    let ws = NSWorkspace::sharedWorkspace();
    let bid = NSString::from_str(bundle_id);
    ws.URLForApplicationWithBundleIdentifier(&bid)
}

#[cfg(target_os = "macos")]
fn is_bundle_installed(bundle_id: &str) -> bool {
    app_url_for_bundle_id(bundle_id).is_some()
}

#[cfg(not(target_os = "macos"))]
fn is_bundle_installed(_bundle_id: &str) -> bool {
    false
}

#[cfg(target_os = "macos")]
fn app_name_for_bundle_id(bundle_id: &str) -> Option<String> {
    use objc2_foundation::NSBundle;

    let app_url = app_url_for_bundle_id(bundle_id)?;
    let path = app_url.path()?.to_string();
    if let Some(bundle) = NSBundle::bundleWithURL(&app_url)
        && let Some(info) = bundle.infoDictionary()
    {
        for key in ["CFBundleDisplayName", "CFBundleName"] {
            let k = objc2_foundation::NSString::from_str(key);
            if let Some(val) = info.objectForKey(&k)
                && let Ok(s) = val.downcast::<objc2_foundation::NSString>()
            {
                let out = s.to_string();
                if !out.is_empty() {
                    return Some(out);
                }
            }
        }
    }
    std::path::Path::new(&path)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_string)
}

#[cfg(target_os = "macos")]
fn set_default_handler_for_scheme(app_url: &objc2_foundation::NSURL, scheme: &str) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;

    let ws = NSWorkspace::sharedWorkspace();
    let scheme_ns = NSString::from_str(scheme);
    let nil_handler: *mut AnyObject = std::ptr::null_mut();
    unsafe {
        let _: () = msg_send![
            &*ws,
            setDefaultApplicationAtURL: app_url,
            toOpenURLsWithScheme: &*scheme_ns,
            completionHandler: nil_handler
        ];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_github_pr_urls_and_tabs() {
        let link = parse_github_link("https://github.com/acme/desktop/pull/42")
            .expect("should parse PR url");
        match link {
            GithubLink::Pr { pr, tab } => {
                assert_eq!(pr.slug(), "acme/desktop");
                assert_eq!(pr.number, 42);
                assert_eq!(tab, PrTab::Conversation);
            }
            other => panic!("unexpected {other:?}"),
        }

        let files = parse_github_link("https://github.com/acme/desktop/pull/42/files?w=1#diff-abc")
            .expect("should parse /files");
        assert!(matches!(
            files,
            GithubLink::Pr {
                tab: PrTab::Files,
                ..
            }
        ));

        let changes = parse_github_link("https://www.github.com/acme/sup/pull/51/changes")
            .expect("should parse /changes");
        assert!(matches!(
            changes,
            GithubLink::Pr {
                tab: PrTab::Files,
                ..
            }
        ));

        let commits = parse_github_link("https://github.com/acme/sup/pull/51/commits")
            .expect("should parse /commits");
        assert!(matches!(
            commits,
            GithubLink::Pr {
                tab: PrTab::Commits,
                ..
            }
        ));

        let checks = parse_github_link("https://github.com/acme/sup/pull/51/checks")
            .expect("should parse /checks");
        assert!(matches!(
            checks,
            GithubLink::Pr {
                tab: PrTab::Checks,
                ..
            }
        ));

        let sup_scheme =
            parse_github_link("sup://acme/sup/pull/51/files").expect("sup:// should work");
        assert!(matches!(
            sup_scheme,
            GithubLink::Pr {
                tab: PrTab::Files,
                ..
            }
        ));

        let sup_open_query = parse_github_link(
            "sup://open?url=https%3A%2F%2Fgithub.com%2Facme%2Fsup%2Fpull%2F51%2Fcommits",
        )
        .expect("sup://open?url=... should work");
        assert!(matches!(
            sup_open_query,
            GithubLink::Pr {
                tab: PrTab::Commits,
                ..
            }
        ));

        let repo_pulls = parse_github_link("https://github.com/acme/desktop/pulls")
            .expect("should parse /pulls");
        assert_eq!(
            repo_pulls,
            GithubLink::PrList {
                repo_filter: Some("desktop".into())
            }
        );

        let all_pulls = parse_github_link("https://github.com/pulls").expect("should parse /pulls");
        assert_eq!(all_pulls, GithubLink::PrList { repo_filter: None });
    }

    #[test]
    fn test_non_pr_urls_forward_to_browser() {
        assert!(parse_github_link("https://google.com").is_none());
        assert!(parse_github_link("https://linear.app/acme/issue/ENG-1").is_none());
        assert!(parse_github_link("https://github.com/acme/sup").is_none());
        assert!(parse_github_link("https://github.com/acme/sup/issues/12").is_none());
        assert!(parse_github_link("https://github.com/acme/sup/blob/main/README.md").is_none());
        assert!(parse_github_link("https://github.com/settings/profile").is_none());
        assert!(parse_github_link("https://github.com/acme/sup/pull/51/conflicts").is_none());
    }

    #[test]
    fn test_with_browser_bypass() {
        assert_eq!(
            with_browser_bypass("https://github.com/acme/sup/pull/42"),
            "https://github.com/acme/sup/pull/42?sup_web=1"
        );
        assert_eq!(
            with_browser_bypass("https://github.com/acme/sup/pull/42/files?w=1#diff-1"),
            "https://github.com/acme/sup/pull/42/files?w=1&sup_web=1#diff-1"
        );
        // Non-PR URLs are left untouched
        assert_eq!(
            with_browser_bypass("https://github.com/superultrainc/sup"),
            "https://github.com/superultrainc/sup"
        );
        // Idempotent
        assert_eq!(
            with_browser_bypass("https://github.com/acme/sup/pull/42?sup_web=1"),
            "https://github.com/acme/sup/pull/42?sup_web=1"
        );
    }

    #[test]
    fn test_extensions_url_for_browser_and_bundle_copy() {
        assert_eq!(
            extensions_url_for_browser("net.imput.helium"),
            ("chrome://extensions", false, false)
        );
        assert_eq!(
            extensions_url_for_browser("company.thebrowser.Browser"),
            ("arc://extensions", false, false)
        );
        assert_eq!(
            extensions_url_for_browser("com.brave.Browser"),
            ("brave://extensions", false, false)
        );
        assert_eq!(
            extensions_url_for_browser("org.mozilla.firefox"),
            ("about:debugging#/runtime/this-firefox", true, false)
        );
        assert_eq!(
            extensions_url_for_browser("com.apple.Safari"),
            ("chrome://extensions", false, true)
        );

        let src = bundled_extension_source_dir().expect("repo extension/ should be found");
        let tmp = std::env::temp_dir().join(format!("sup-ext-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        copy_extension_dir(&src, &tmp).expect("copy_extension_dir should succeed");
        assert!(tmp.join("manifest.json").is_file());
        assert!(tmp.join("redirect.html").is_file());
        assert!(tmp.join("icons/icon-128.png").is_file());
        let _ = fs::remove_dir_all(&tmp);
    }
}
