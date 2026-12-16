//! System-wide GitHub PR URL parsing, macOS default-browser routing, fallback browser
//! persistence (`~/.cache/sup/browser-bundle-id`), and cold/warm launch URL dispatch.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use crate::github::cache_dir;
use crate::model::{Owner, PR, Repository};
use crate::ui::pr_view::PrTab;

pub const SUP_BUNDLE_ID: &str = "com.superultra.sup";

#[derive(Clone, Debug, PartialEq)]
pub enum GithubLink {
    Pr { pr: PR, tab: PrTab },
    PrList { repo_filter: Option<String> },
}

/// Parses a GitHub PR URL (or `sup://` deep link) into a `GithubLink` that Sup handles natively.
/// Returns `None` for non-PR GitHub URLs (issues, files, actions, settings) and all other websites
/// so they seamlessly forward to the user's real browser.
pub fn parse_github_link(raw_url: &str) -> Option<GithubLink> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Strip query string and #fragment first
    let without_frag = trimmed.split('#').next().unwrap_or(trimmed);
    let clean = without_frag
        .split('?')
        .next()
        .unwrap_or(without_frag)
        .trim_end_matches('/');

    // Support custom `sup://` scheme (e.g. `sup://owner/repo/pull/123` or `sup://github.com/owner/repo/pull/123`)
    if let Some(rest) = strip_scheme_ci(clean, "sup://") {
        let rest = rest
            .strip_prefix("github.com/")
            .or_else(|| rest.strip_prefix("www.github.com/"))
            .unwrap_or(rest);
        return parse_github_path(rest);
    }

    // Standard `http://` or `https://` GitHub URL
    let after_scheme = strip_scheme_ci(clean, "https://")
        .or_else(|| strip_scheme_ci(clean, "http://"))?;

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

fn strip_scheme_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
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
        let pr = PR {
            number: num,
            repository: Repository {
                name: repo.to_string(),
                owner: Owner {
                    login: owner.to_string(),
                },
            },
            ..Default::default()
        };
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
// Fallback browser detection, persistence, and macOS default-handler routing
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

pub fn set_fallback_browser(bundle_id: &str) {
    let id = bundle_id.trim();
    if id.is_empty() || id.eq_ignore_ascii_case(SUP_BUNDLE_ID) {
        return;
    }
    let path = browser_pref_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, id);
}

/// Checks macOS's current default `https` handler; if it's a real browser (not Sup),
/// remembers it in `~/.cache/sup/browser-bundle-id` so Sup knows where to forward non-PR links.
pub fn remember_current_browser() {
    if let Some(cur) = current_system_https_handler_bundle_id()
        && !cur.eq_ignore_ascii_case(SUP_BUNDLE_ID)
    {
        set_fallback_browser(&cur);
    }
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
    bundle_id.rsplit('.').next().unwrap_or(bundle_id).to_string()
}

/// Returns the bundle ID of the user's real browser (never Sup).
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

/// Lists installed real browsers on this Mac (excluding Sup) for the Command Palette selector.
pub fn installed_browsers() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let saved = load_saved_browser_id();
    if let Some(ref s) = saved
        && is_bundle_installed(s)
        && !KNOWN_BROWSERS
            .iter()
            .any(|(id, _)| id.eq_ignore_ascii_case(s))
    {
        out.push((s.clone(), browser_display_name(s)));
    }
    for (id, name) in KNOWN_BROWSERS {
        if is_bundle_installed(id) {
            out.push(((*id).to_string(), (*name).to_string()));
        }
    }
    out
}

/// Opens `url` directly in the user's real browser (`open -b <bundle_id>`) so it NEVER loops
/// back into Sup even when Sup is the system default `http`/`https` handler.
pub fn open_url_in_browser(url: &str, background: bool) {
    let browser_id = fallback_browser_bundle_id();
    let mut cmd = Command::new("open");
    if background {
        cmd.arg("-g");
    }
    cmd.args(["-b", &browser_id, url]);
    let _ = cmd.spawn();
}

/// Asks macOS to set Sup.app as the default `http`/`https` handler (triggers macOS's standard
/// user-consent confirmation dialog). Always saves the current real browser first!
pub fn request_enable_github_link_interception() -> Result<(), String> {
    remember_current_browser();
    #[cfg(target_os = "macos")]
    {
        let app_url = sup_app_bundle_url()
            .ok_or_else(|| "Run Sup from /Applications/Sup.app to enable system link handling".to_string())?;
        set_default_handler_for_scheme(&app_url, "http");
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err("Only supported on macOS".to_string())
    }
}

/// Asks macOS to restore the user's saved real browser as the default `http`/`https` handler.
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

#[cfg(target_os = "macos")]
fn current_system_https_handler_bundle_id() -> Option<String> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSBundle, NSString, NSURL};

    let url_str = NSString::from_str("https://example.com");
    let url = NSURL::URLWithString(&url_str)?;
    let ws = NSWorkspace::sharedWorkspace();
    let app_url = ws.URLForApplicationToOpenURL(&url)?;
    let bundle = NSBundle::bundleWithURL(&app_url)?;
    bundle.bundleIdentifier().map(|s| s.to_string())
}

#[cfg(not(target_os = "macos"))]
fn current_system_https_handler_bundle_id() -> Option<String> {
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
fn sup_app_bundle_url() -> Option<objc2::rc::Retained<objc2_foundation::NSURL>> {
    use objc2_foundation::{NSBundle, NSString, NSURL};

    let main_bundle = NSBundle::mainBundle();
    let path = main_bundle.bundlePath().to_string();
    if path.ends_with(".app") {
        return Some(NSURL::fileURLWithPath(&NSString::from_str(&path)));
    }
    let apps_path = "/Applications/Sup.app";
    if std::path::Path::new(apps_path).exists() {
        return Some(NSURL::fileURLWithPath(&NSString::from_str(apps_path)));
    }
    app_url_for_bundle_id(SUP_BUNDLE_ID)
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
        let link = parse_github_link("https://github.com/superultrainc/superwhisper-macos/pull/1289")
            .expect("should parse PR url");
        match link {
            GithubLink::Pr { pr, tab } => {
                assert_eq!(pr.slug(), "superultrainc/superwhisper-macos");
                assert_eq!(pr.number, 1289);
                assert_eq!(tab, PrTab::Conversation);
            }
            other => panic!("unexpected {other:?}"),
        }

        let files = parse_github_link(
            "https://github.com/superultrainc/superwhisper-macos/pull/1289/files?w=1#diff-abc",
        )
        .expect("should parse /files");
        assert!(matches!(files, GithubLink::Pr { tab: PrTab::Files, .. }));

        let changes = parse_github_link(
            "https://www.github.com/superultrainc/sup/pull/51/changes",
        )
        .expect("should parse /changes");
        assert!(matches!(changes, GithubLink::Pr { tab: PrTab::Files, .. }));

        let commits = parse_github_link("https://github.com/superultrainc/sup/pull/51/commits")
            .expect("should parse /commits");
        assert!(matches!(commits, GithubLink::Pr { tab: PrTab::Commits, .. }));

        let checks = parse_github_link("https://github.com/superultrainc/sup/pull/51/checks")
            .expect("should parse /checks");
        assert!(matches!(checks, GithubLink::Pr { tab: PrTab::Checks, .. }));

        let sup_scheme =
            parse_github_link("sup://superultrainc/sup/pull/51/files").expect("sup:// should work");
        assert!(matches!(
            sup_scheme,
            GithubLink::Pr { tab: PrTab::Files, .. }
        ));

        let repo_pulls =
            parse_github_link("https://github.com/superultrainc/superwhisper-macos/pulls")
                .expect("should parse /pulls");
        assert_eq!(
            repo_pulls,
            GithubLink::PrList {
                repo_filter: Some("superwhisper-macos".into())
            }
        );

        let all_pulls = parse_github_link("https://github.com/pulls").expect("should parse /pulls");
        assert_eq!(all_pulls, GithubLink::PrList { repo_filter: None });
    }

    #[test]
    fn test_non_pr_urls_forward_to_browser() {
        assert!(parse_github_link("https://google.com").is_none());
        assert!(parse_github_link("https://linear.app/superultra/issue/SUP-1").is_none());
        assert!(parse_github_link("https://github.com/superultrainc/sup").is_none());
        assert!(parse_github_link("https://github.com/superultrainc/sup/issues/12").is_none());
        assert!(parse_github_link("https://github.com/superultrainc/sup/blob/main/README.md").is_none());
        assert!(parse_github_link("https://github.com/settings/profile").is_none());
        assert!(parse_github_link("https://github.com/superultrainc/sup/pull/51/conflicts").is_none());
    }
}
