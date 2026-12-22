//! Native macOS self-updater backed by `superultrainc/sup` GitHub Releases.
//!
//! Security model (no Sparkle or separate signing key required):
//! 1. Discover latest macOS release (`vX.Y.Z` or `gpui-vX.Y.Z`) that ships `Sup-*-macos-<arch>.zip` + `SHA256SUMS.txt`.
//! 2. Download `SHA256SUMS.txt` and stream-download the `.zip`, verifying SHA-256 before unpacking.
//! 3. Unpack with `ditto -xk` into a same-filesystem staging dir next to the target `.app`.
//! 4. Verify `codesign --verify --deep --strict` AND matching Developer ID Team ID + bundle identifier.
//! 5. Atomically swap `Sup.app` via `renamex_np(..., RENAME_SWAP)` (with rollback-safe fallback) and relaunch.

use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::github::{DEFAULT_GITHUB_API, SUP_REPO_SLUG, cache_dir, cached_gh_token_optional};
use crate::url_handler::SUP_BUNDLE_ID;

pub const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// SuperUltra, Inc. Apple Developer ID Team Identifier (used as fallback when running an ad-hoc dev `.app`).
pub const OFFICIAL_TEAM_ID: &str = "XDP69BYUP9";
const MAX_ARCHIVE_BYTES: u64 = 250 * 1024 * 1024;
const MAX_CHECKSUMS_BYTES: u64 = 1024 * 1024;
const CHECK_TIMEOUT: Duration = Duration::from_secs(12);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);

// ---------------------------------------------------------------------------
// SemVer parsing & comparison
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl SemVer {
    pub fn display_version(&self) -> String {
        match &self.pre {
            Some(pre) => format!("{}.{}.{}-{pre}", self.major, self.minor, self.patch),
            None => format!("{}.{}.{}", self.major, self.minor, self.patch),
        }
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_prerelease(a, b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut a_parts = a.split('.');
    let mut b_parts = b.split('.');
    loop {
        match (a_parts.next(), b_parts.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ap), Some(bp)) => {
                let ord = match (ap.parse::<u64>(), bp.parse::<u64>()) {
                    (Ok(an), Ok(bn)) => an.cmp(&bn),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => ap.cmp(bp),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

/// Parses both legacy `gpui-vX.Y.Z` and clean `vX.Y.Z` tags (with optional `-pre` / `+build`).
pub fn parse_release_tag(raw: &str) -> Option<SemVer> {
    let s = raw.trim();
    let s = s.strip_prefix("gpui-").unwrap_or(s);
    let s = s
        .strip_prefix('v')
        .or_else(|| s.strip_prefix('V'))
        .unwrap_or(s);
    // Drop +build metadata per SemVer 2.0.0.
    let s = s.split('+').next().unwrap_or(s);
    let (core, pre) = match s.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p.to_string())),
        Some(_) => return None,
        None => (s, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer {
        major,
        minor,
        patch,
        pre,
    })
}

/// Returns `true` if `candidate` is strictly newer than `current`.
pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    let (Some(cand), Some(cur)) = (parse_release_tag(candidate), parse_release_tag(current)) else {
        return false;
    };
    cand > cur
}

// ---------------------------------------------------------------------------
// GitHub Release models & discovery
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Deserialize)]
pub struct GhAsset {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub browser_download_url: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct GhRelease {
    #[serde(default)]
    pub tag_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub published_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub assets: Vec<GhAsset>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub name: String,
    pub html_url: String,
    pub notes: String,
    pub published_at: Option<DateTime<Utc>>,
    pub zip_asset_name: String,
    pub zip_download_url: String,
    pub zip_size: u64,
    pub checksums_download_url: String,
}

pub fn current_macos_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else {
        std::env::consts::ARCH
    }
}

/// Finds the matching `Sup-*-macos-<arch>.zip` asset, falling back to `Sup-*-macos-universal.zip`.
pub fn select_macos_zip_asset<'a>(assets: &'a [GhAsset], arch: &str) -> Option<&'a GhAsset> {
    let exact_suffix = format!("-macos-{arch}.zip");
    if let Some(a) = assets
        .iter()
        .find(|a| a.name.starts_with("Sup-") && a.name.ends_with(&exact_suffix))
    {
        return Some(a);
    }
    assets
        .iter()
        .find(|a| a.name.starts_with("Sup-") && a.name.ends_with("-macos-universal.zip"))
}

/// Selects the highest-version published macOS GPUI release that ships both a matching `.zip`
/// and `SHA256SUMS.txt`. Go-TUI-only releases (no `Sup-*-macos-*.zip`) and drafts are ignored.
pub fn select_latest_macos_release(releases: &[GhRelease], arch: &str) -> Option<ReleaseInfo> {
    let mut best: Option<(SemVer, bool, Option<DateTime<Utc>>, ReleaseInfo)> = None;

    for rel in releases {
        if rel.draft {
            continue;
        }
        let Some(ver) = parse_release_tag(&rel.tag_name) else {
            continue;
        };
        let Some(zip) = select_macos_zip_asset(&rel.assets, arch) else {
            continue;
        };
        let Some(sums) = rel.assets.iter().find(|a| a.name == "SHA256SUMS.txt") else {
            continue;
        };
        if zip.browser_download_url.is_empty() || sums.browser_download_url.is_empty() {
            continue;
        }

        let stable = !rel.prerelease;
        let is_better = match &best {
            None => true,
            Some((best_ver, best_stable, best_pub, _)) => {
                (&ver, stable, rel.published_at) > (best_ver, *best_stable, *best_pub)
            }
        };
        if is_better {
            let info = ReleaseInfo {
                tag: rel.tag_name.clone(),
                version: ver.display_version(),
                name: if rel.name.trim().is_empty() {
                    format!("Sup {}", ver.display_version())
                } else {
                    rel.name.trim().to_string()
                },
                html_url: rel.html_url.clone(),
                notes: rel.body.trim().to_string(),
                published_at: rel.published_at,
                zip_asset_name: zip.name.clone(),
                zip_download_url: zip.browser_download_url.clone(),
                zip_size: zip.size,
                checksums_download_url: sums.browser_download_url.clone(),
            };
            best = Some((ver, stable, rel.published_at, info));
        }
    }

    best.map(|(_, _, _, info)| info)
}

// ---------------------------------------------------------------------------
// Running bundle & version detection
// ---------------------------------------------------------------------------

/// Given a binary path, returns the enclosing `.app` bundle path if the executable resides at
/// `<Something>.app/Contents/MacOS/<bin>`.
pub fn app_bundle_from_exe(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let bundle_dir = contents_dir.parent()?;
    if bundle_dir.extension()?.to_str()? != "app" {
        return None;
    }
    Some(bundle_dir.to_path_buf())
}

pub fn current_app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let resolved = fs::canonicalize(&exe).unwrap_or(exe);
    app_bundle_from_exe(&resolved)
}

/// Reads `CFBundleShortVersionString` from `<bundle>/Contents/Info.plist`.
pub fn read_bundle_version(bundle: &Path) -> Option<String> {
    let plist = fs::read_to_string(bundle.join("Contents").join("Info.plist")).ok()?;
    parse_plist_string_value(&plist, "CFBundleShortVersionString")
}

fn parse_plist_string_value(plist_xml: &str, key: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let start = plist_xml.find(&needle)? + needle.len();
    let rest = &plist_xml[start..];
    let open = rest.find("<string>")? + "<string>".len();
    let after_open = &rest[open..];
    let close = after_open.find("</string>")?;
    let val = after_open[..close].trim();
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

/// Returns the running bundle's `CFBundleShortVersionString`, falling back to `CARGO_PKG_VERSION`.
pub fn current_app_version() -> String {
    if let Some(bundle) = current_app_bundle()
        && let Some(ver) = read_bundle_version(&bundle)
    {
        return ver;
    }
    env!("CARGO_PKG_VERSION").to_string()
}

// ---------------------------------------------------------------------------
// 24-hour check cache & per-version dismissal
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UpdateCheckCache {
    #[serde(default)]
    pub checked_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub latest: Option<ReleaseInfo>,
    #[serde(default)]
    pub dismissed_version: Option<String>,
}

pub fn update_cache_path() -> PathBuf {
    cache_dir().join("macos-update-check.json")
}

pub fn is_update_check_disabled() -> bool {
    std::env::var("SUP_NO_UPDATE_CHECK")
        .map(|v| v.trim() == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

pub fn load_update_cache(path: &Path) -> UpdateCheckCache {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save_update_cache(path: &Path, cache: &UpdateCheckCache) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let Ok(bytes) = serde_json::to_vec_pretty(cache) else {
        return;
    };
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    if fs::write(&tmp, bytes).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

pub fn should_fetch_check(
    cache: &UpdateCheckCache,
    now: DateTime<Utc>,
    interval: Duration,
) -> bool {
    let Some(prev) = cache.checked_at else {
        return true;
    };
    let Ok(delta) = now.signed_duration_since(prev).to_std() else {
        // Clock moved backwards — re-check rather than staying stuck forever.
        return true;
    };
    delta >= interval
}

/// Runs a throttled background update check (at most once per `UPDATE_CHECK_INTERVAL`).
/// Records failures too so offline launches don't retry on every startup.
/// Returns `Some(release)` only when a newer version is available and not dismissed.
pub fn check_for_update_throttled<F>(
    cache_path: &Path,
    now: DateTime<Utc>,
    current_version: &str,
    fetch: F,
) -> Option<ReleaseInfo>
where
    F: FnOnce() -> Result<Option<ReleaseInfo>>,
{
    let mut cache = load_update_cache(cache_path);
    if should_fetch_check(&cache, now, UPDATE_CHECK_INTERVAL) {
        match fetch() {
            Ok(latest) => {
                cache.checked_at = Some(now);
                cache.latest = latest;
            }
            Err(_) => {
                // Record check timestamp even on offline/rate-limit failure to avoid retrying every launch.
                cache.checked_at = Some(now);
            }
        }
        save_update_cache(cache_path, &cache);
    }

    let rel = cache.latest?;
    if !is_newer_version(&rel.version, current_version) {
        return None;
    }
    if cache.dismissed_version.as_deref() == Some(rel.version.as_str()) {
        return None;
    }
    Some(rel)
}

pub fn dismiss_update_version(cache_path: &Path, version: &str) {
    let mut cache = load_update_cache(cache_path);
    cache.dismissed_version = Some(version.to_string());
    save_update_cache(cache_path, &cache);
}

// ---------------------------------------------------------------------------
// HTTP client (GitHub Releases API & asset downloads)
// ---------------------------------------------------------------------------

fn build_http_agent(timeout: Duration) -> Result<ureq::Agent> {
    let tls = std::sync::Arc::new(
        ureq::native_tls::TlsConnector::new().context("failed to initialize native TLS")?,
    );
    Ok(ureq::AgentBuilder::new()
        .tls_connector(tls)
        .timeout(timeout)
        .user_agent(&format!("sup-gpui/{}", env!("CARGO_PKG_VERSION")))
        .build())
}

fn fetch_releases_json(
    agent: &ureq::Agent,
    api_base: &str,
    repo: &str,
    token: Option<&str>,
) -> Result<(u16, Vec<u8>)> {
    let url = format!("{api_base}/repos/{repo}/releases?per_page=30");
    let mut req = agent
        .get(&url)
        .set("Accept", "application/vnd.github+json")
        .set("X-GitHub-Api-Version", "2022-11-28");
    if let Some(tok) = token
        && !tok.is_empty()
    {
        req = req.set("Authorization", &format!("Bearer {tok}"));
    }
    match req.call() {
        Ok(resp) => {
            let status = resp.status();
            let mut bytes = Vec::new();
            resp.into_reader()
                .take(4 * 1024 * 1024)
                .read_to_end(&mut bytes)?;
            Ok((status, bytes))
        }
        Err(ureq::Error::Status(status, resp)) => {
            let mut bytes = Vec::new();
            let _ = resp.into_reader().take(64 * 1024).read_to_end(&mut bytes);
            Ok((status, bytes))
        }
        Err(e) => Err(anyhow!("GitHub Releases request failed: {e}")),
    }
}

/// Fetches the latest published macOS release from GitHub Releases.
pub fn fetch_latest_macos_release(
    api_base: &str,
    repo: &str,
    arch: &str,
    token: Option<&str>,
) -> Result<Option<ReleaseInfo>> {
    let agent = build_http_agent(CHECK_TIMEOUT)?;
    let (mut status, mut data) = fetch_releases_json(&agent, api_base, repo, token)?;
    // Fall back to unauthenticated request on 401 for public repos.
    if status == 401 && token.is_some() {
        let res = fetch_releases_json(&agent, api_base, repo, None)?;
        status = res.0;
        data = res.1;
    }
    if status == 403 {
        bail!("GitHub API rate limit reached; try again later");
    }
    if status >= 400 {
        bail!("GitHub Releases API returned HTTP {status}");
    }
    let releases: Vec<GhRelease> =
        serde_json::from_slice(&data).context("failed to parse GitHub Releases JSON")?;
    Ok(select_latest_macos_release(&releases, arch))
}

/// Live check used by manual "Check for Updates…" (bypasses 24h throttle and updates cache).
pub fn check_latest_live() -> Result<Option<ReleaseInfo>> {
    let token = cached_gh_token_optional();
    let latest = fetch_latest_macos_release(
        DEFAULT_GITHUB_API,
        SUP_REPO_SLUG,
        current_macos_arch(),
        token.as_deref(),
    )?;
    let path = update_cache_path();
    let mut cache = load_update_cache(&path);
    cache.checked_at = Some(Utc::now());
    cache.latest = latest.clone();
    save_update_cache(&path, &cache);
    Ok(latest)
}

/// Quiet startup check: at most once every 24h, silent on offline/rate-limit errors.
pub fn check_background_startup() -> Option<ReleaseInfo> {
    if is_update_check_disabled() {
        return None;
    }
    let current = current_app_version();
    let path = update_cache_path();
    let token = cached_gh_token_optional();
    check_for_update_throttled(&path, Utc::now(), &current, || {
        fetch_latest_macos_release(
            DEFAULT_GITHUB_API,
            SUP_REPO_SLUG,
            current_macos_arch(),
            token.as_deref(),
        )
    })
}

// ---------------------------------------------------------------------------
// SHA-256 checksum parsing & verification
// ---------------------------------------------------------------------------

/// Parses a `shasum -a 256` file (`<hex>  <filename>`) and returns the lowercase SHA-256 hex digest.
pub fn parse_sha256sums(content: &str, asset_name: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut split = trimmed.splitn(2, |c: char| c.is_ascii_whitespace());
        let hash = split.next()?.trim();
        let raw_name = split.next()?.trim();
        let name = raw_name
            .strip_prefix('*')
            .unwrap_or(raw_name)
            .strip_prefix("./")
            .unwrap_or_else(|| raw_name.strip_prefix('*').unwrap_or(raw_name));
        if name == asset_name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file =
        File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

pub fn verify_sha256_file(path: &Path, expected_hex: &str) -> Result<()> {
    let want = expected_hex.trim().to_ascii_lowercase();
    if want.len() != 64 || !want.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("invalid expected SHA-256 digest");
    }
    let got = sha256_file(path)?;
    if got != want {
        bail!(
            "SHA-256 checksum mismatch (expected {}…, got {}…)",
            &want[..12],
            &got[..12]
        );
    }
    Ok(())
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

// ---------------------------------------------------------------------------
// Codesign & Team ID verification
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CodesignInfo {
    pub identifier: Option<String>,
    pub team_id: Option<String>,
}

pub fn parse_codesign_info(stderr: &str) -> CodesignInfo {
    let mut info = CodesignInfo::default();
    for line in stderr.lines() {
        let line = line.trim();
        if let Some(val) = line.strip_prefix("Identifier=") {
            let v = val.trim();
            if !v.is_empty() && !v.eq_ignore_ascii_case("not set") {
                info.identifier = Some(v.to_string());
            }
        } else if let Some(val) = line.strip_prefix("TeamIdentifier=") {
            let v = val.trim();
            if !v.is_empty() && !v.eq_ignore_ascii_case("not set") {
                info.team_id = Some(v.to_string());
            }
        }
    }
    info
}

pub fn inspect_codesign(app_path: &Path) -> Result<CodesignInfo> {
    let out = Command::new("/usr/bin/codesign")
        .args(["-dv", "--verbose=4"])
        .arg(app_path)
        .output()
        .context("failed to run codesign")?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        bail!(
            "codesign inspection failed for {}: {}",
            app_path.display(),
            msg.trim()
        );
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    Ok(parse_codesign_info(&stderr))
}

/// Validates that the downloaded bundle has a real Developer ID Team ID matching the running bundle
/// (or `fallback_team_id` when running an ad-hoc local `.app` build) and matching bundle ID.
pub fn validate_codesign_match(
    running: &CodesignInfo,
    staged: &CodesignInfo,
    fallback_team_id: &str,
) -> Result<()> {
    let staged_team = staged
        .team_id
        .as_deref()
        .ok_or_else(|| anyhow!("downloaded Sup.app has no Developer ID Team Identifier"))?;

    let expected_team = running.team_id.as_deref().unwrap_or(fallback_team_id);
    if staged_team != expected_team {
        bail!(
            "code signature Team ID mismatch (expected {expected_team}, got {staged_team}); aborting update"
        );
    }

    let expected_id = running.identifier.as_deref().unwrap_or(SUP_BUNDLE_ID);
    let staged_id = staged
        .identifier
        .as_deref()
        .ok_or_else(|| anyhow!("downloaded Sup.app has no bundle identifier"))?;
    if staged_id != expected_id {
        bail!(
            "bundle identifier mismatch (expected {expected_id}, got {staged_id}); aborting update"
        );
    }
    Ok(())
}

/// Runs `codesign --verify --deep --strict` on `staged_app` and enforces Team ID + Bundle ID match.
pub fn verify_bundle_signature(running_app: &Path, staged_app: &Path) -> Result<()> {
    let verify = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(staged_app)
        .output()
        .context("failed to run codesign --verify")?;
    if !verify.status.success() {
        let err = String::from_utf8_lossy(&verify.stderr);
        bail!(
            "downloaded Sup.app failed code signature verification: {}",
            err.trim()
        );
    }

    let staged_info = inspect_codesign(staged_app)?;
    let running_info = inspect_codesign(running_app).unwrap_or_default();
    validate_codesign_match(&running_info, &staged_info, OFFICIAL_TEAM_ID)
}

// ---------------------------------------------------------------------------
// Pre-flight target validation, staging, unpack, atomic swap & relaunch
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetIssue {
    NotAppBundle { exe_path: PathBuf },
    TranslocatedApp { bundle_path: PathBuf },
    ReadOnlyInstallDir { dir: PathBuf },
}

impl std::fmt::Display for TargetIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAppBundle { exe_path } => write!(
                f,
                "Self-update requires running from Sup.app (current binary: {}). Download Sup.app from GitHub Releases to install.",
                exe_path.display()
            ),
            Self::TranslocatedApp { .. } => write!(
                f,
                "Sup is running from a read-only translocated path. Move Sup.app to /Applications and relaunch to enable self-update."
            ),
            Self::ReadOnlyInstallDir { dir } => write!(
                f,
                "Cannot write to {} (permission denied). Download the release manually or move Sup.app to ~/Applications.",
                dir.display()
            ),
        }
    }
}

/// Checks whether the given executable path is an updatable `.app` bundle inside a writable folder.
pub fn check_install_target_from_exe(exe_path: &Path) -> std::result::Result<PathBuf, TargetIssue> {
    let Some(bundle) = app_bundle_from_exe(exe_path) else {
        return Err(TargetIssue::NotAppBundle {
            exe_path: exe_path.to_path_buf(),
        });
    };
    check_install_target_bundle(&bundle)?;
    Ok(bundle)
}

pub fn check_install_target_bundle(bundle: &Path) -> std::result::Result<(), TargetIssue> {
    if bundle.to_string_lossy().contains("/AppTranslocation/") {
        return Err(TargetIssue::TranslocatedApp {
            bundle_path: bundle.to_path_buf(),
        });
    }
    let Some(parent) = bundle.parent() else {
        return Err(TargetIssue::ReadOnlyInstallDir {
            dir: bundle.to_path_buf(),
        });
    };
    let probe = parent.join(format!(".sup-update-probe-{}", std::process::id()));
    match File::create(&probe) {
        Ok(f) => {
            drop(f);
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(_) => Err(TargetIssue::ReadOnlyInstallDir {
            dir: parent.to_path_buf(),
        }),
    }
}

/// Checks if the current process can self-update in place.
pub fn check_current_install_target() -> std::result::Result<PathBuf, TargetIssue> {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("sup-gpui"));
    let resolved = fs::canonicalize(&exe).unwrap_or(exe);
    check_install_target_from_exe(&resolved)
}

/// Unpacks a `.zip` archive with macOS `ditto -xk` and locates the unpacked `Sup.app` bundle.
pub fn unpack_zip_ditto(zip_path: &Path, dest_dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dest_dir)
        .with_context(|| format!("failed to create unpack dir {}", dest_dir.display()))?;
    let out = Command::new("/usr/bin/ditto")
        .args(["-xk"])
        .arg(zip_path)
        .arg(dest_dir)
        .output()
        .context("failed to run ditto -xk")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("failed to unpack update archive: {}", err.trim());
    }

    let preferred = dest_dir.join("Sup.app");
    let app_path = if preferred.is_dir() {
        preferred
    } else {
        let mut found = None;
        for entry in fs::read_dir(dest_dir)? {
            let entry = entry?;
            let p = entry.path();
            if p.is_dir() && p.extension().and_then(|s| s.to_str()) == Some("app") {
                found = Some(p);
                break;
            }
        }
        found.ok_or_else(|| anyhow!("update archive does not contain Sup.app"))?
    };

    let bin = app_path.join("Contents").join("MacOS").join("sup-gpui");
    if !bin.is_file() {
        bail!("unpacked Sup.app is missing Contents/MacOS/sup-gpui");
    }
    Ok(app_path)
}

/// Atomically exchanges `target_app` and `staged_app` on the same filesystem.
/// Uses macOS `renamex_np(..., RENAME_SWAP)` for a zero-gap kernel swap, with rollback-safe
/// two-step rename fallback for filesystems that don't support `RENAME_SWAP`.
pub fn swap_app_bundle(target_app: &Path, staged_app: &Path) -> Result<()> {
    if !target_app.is_dir() {
        bail!("target bundle does not exist: {}", target_app.display());
    }
    if !staged_app.is_dir() {
        bail!("staged bundle does not exist: {}", staged_app.display());
    }

    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        const RENAME_SWAP: u32 = 0x0000_0002;
        unsafe extern "C" {
            fn renamex_np(
                from: *const std::ffi::c_char,
                to: *const std::ffi::c_char,
                flags: u32,
            ) -> std::ffi::c_int;
        }

        let from = CString::new(staged_app.as_os_str().as_bytes())
            .context("invalid staged bundle path")?;
        let to = CString::new(target_app.as_os_str().as_bytes())
            .context("invalid target bundle path")?;
        let rc = unsafe { renamex_np(from.as_ptr(), to.as_ptr(), RENAME_SWAP) };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        let raw = err.raw_os_error().unwrap_or(0);
        // Only fall back on filesystems that don't support RENAME_SWAP (ENOTSUP=45, EINVAL=22).
        if raw != 45 && raw != 22 {
            return Err(anyhow!(
                "failed to swap {} with updated bundle: {err}",
                target_app.display()
            ));
        }
    }

    // Rollback-safe two-step swap fallback.
    let parent = target_app
        .parent()
        .ok_or_else(|| anyhow!("target bundle has no parent directory"))?;
    let backup = parent.join(format!(".Sup.app.backup-{}", std::process::id()));
    let _ = fs::remove_dir_all(&backup);

    fs::rename(target_app, &backup)
        .with_context(|| format!("failed to move existing {} aside", target_app.display()))?;
    if let Err(e) = fs::rename(staged_app, target_app) {
        // Restore original bundle on failure so the app is never left missing.
        let _ = fs::rename(&backup, target_app);
        return Err(anyhow!(
            "failed to install updated {}: {e}",
            target_app.display()
        ));
    }
    // Move the old bundle into `staged_app`'s slot so caller cleanup removes it uniformly.
    let _ = fs::rename(&backup, staged_app);
    Ok(())
}

/// Guard that ensures the hidden `.sup-update-*` staging folder is always removed on drop.
struct StagingDirGuard {
    path: PathBuf,
}

impl StagingDirGuard {
    fn create_in(parent: &Path) -> Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = parent.join(format!(".sup-update-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path)
            .with_context(|| format!("failed to create staging dir in {}", parent.display()))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StagingDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Clone, Debug)]
pub enum InstallStage {
    FetchingChecksums,
    Downloading { downloaded: u64, total: u64 },
    VerifyingChecksum,
    Unpacking,
    VerifyingSignature,
    Installing,
}

fn download_text(agent: &ureq::Agent, url: &str, max_bytes: u64) -> Result<String> {
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| anyhow!("download failed ({url}): {e}"))?;
    let mut bytes = Vec::new();
    resp.into_reader()
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        bail!("downloaded file exceeded safety size limit");
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn download_zip_with_progress(
    agent: &ureq::Agent,
    url: &str,
    expected_size: u64,
    dest_path: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(InstallStage),
) -> Result<String> {
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| anyhow!("failed to download update archive: {e}"))?;
    let total = resp
        .header("Content-Length")
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(expected_size);

    let mut reader = resp.into_reader();
    let mut out = File::create(dest_path)
        .with_context(|| format!("failed to create {}", dest_path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_reported: u64 = 0;

    on_progress(InstallStage::Downloading {
        downloaded: 0,
        total,
    });

    loop {
        if cancel.load(AtomicOrdering::Relaxed) {
            bail!("Update cancelled");
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > MAX_ARCHIVE_BYTES {
            bail!("update archive exceeds maximum allowed size ({MAX_ARCHIVE_BYTES} bytes)");
        }
        out.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        if downloaded - last_reported >= 64 * 1024 || (total > 0 && downloaded >= total) {
            last_reported = downloaded;
            on_progress(InstallStage::Downloading { downloaded, total });
        }
    }
    out.flush()?;
    Ok(hex_lower(&hasher.finalize()))
}

/// Downloads, verifies (SHA-256 + `codesign --verify --deep --strict` + Team ID match),
/// unpacks, and atomically installs `release` over `target_app`.
pub fn download_and_install_to_bundle(
    release: &ReleaseInfo,
    target_app: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(InstallStage),
) -> Result<()> {
    check_install_target_bundle(target_app).map_err(|e| anyhow!("{e}"))?;
    let parent = target_app
        .parent()
        .ok_or_else(|| anyhow!("target bundle has no parent directory"))?;
    let staging = StagingDirGuard::create_in(parent)?;

    let agent = build_http_agent(DOWNLOAD_TIMEOUT)?;

    on_progress(InstallStage::FetchingChecksums);
    if cancel.load(AtomicOrdering::Relaxed) {
        bail!("Update cancelled");
    }
    let sums_text = download_text(&agent, &release.checksums_download_url, MAX_CHECKSUMS_BYTES)
        .context("failed to download SHA256SUMS.txt")?;
    let expected_sha = parse_sha256sums(&sums_text, &release.zip_asset_name).ok_or_else(|| {
        anyhow!(
            "SHA256SUMS.txt has no checksum entry for {}",
            release.zip_asset_name
        )
    })?;

    let zip_path = staging.path().join(&release.zip_asset_name);
    let actual_sha = download_zip_with_progress(
        &agent,
        &release.zip_download_url,
        release.zip_size,
        &zip_path,
        cancel,
        &mut on_progress,
    )?;

    on_progress(InstallStage::VerifyingChecksum);
    if actual_sha != expected_sha {
        bail!(
            "SHA-256 checksum mismatch for {} (expected {}…, got {}…)",
            release.zip_asset_name,
            &expected_sha[..12],
            &actual_sha[..12]
        );
    }
    // Re-verify persisted file on disk before unpacking to guard against write/FS corruption.
    verify_sha256_file(&zip_path, &expected_sha)?;

    if cancel.load(AtomicOrdering::Relaxed) {
        bail!("Update cancelled");
    }

    on_progress(InstallStage::Unpacking);
    let unpacked_dir = staging.path().join("unpacked");
    let staged_app = unpack_zip_ditto(&zip_path, &unpacked_dir)?;

    on_progress(InstallStage::VerifyingSignature);
    verify_bundle_signature(target_app, &staged_app)?;

    if cancel.load(AtomicOrdering::Relaxed) {
        bail!("Update cancelled");
    }

    on_progress(InstallStage::Installing);
    swap_app_bundle(target_app, &staged_app)?;
    // `staging` drops here and removes the swapped-out old bundle + zip cleanly.
    Ok(())
}

/// Spawns a detached shell helper that waits for `old_pid` to exit (up to 10s), then launches `app_path`.
pub fn spawn_relaunch_helper(app_path: &Path, old_pid: u32) -> Result<()> {
    let script = r#"
pid="$1"
app="$2"
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 100 ]; do
  sleep 0.1
  i=$((i + 1))
done
open "$app"
"#;
    Command::new("/bin/sh")
        .args(["-c", script, "_"])
        .arg(old_pid.to_string())
        .arg(app_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("failed to spawn relaunch helper")?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "sup-updater-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_release(
        tag: &str,
        prerelease: bool,
        draft: bool,
        assets: Vec<(&str, &str)>,
    ) -> GhRelease {
        GhRelease {
            tag_name: tag.to_string(),
            name: format!("Release {tag}"),
            body: format!("Notes for {tag}"),
            html_url: format!("https://github.com/superultrainc/sup/releases/tag/{tag}"),
            draft,
            prerelease,
            published_at: Some(Utc::now()),
            assets: assets
                .into_iter()
                .map(|(n, u)| GhAsset {
                    name: n.to_string(),
                    size: 12345,
                    browser_download_url: u.to_string(),
                })
                .collect(),
        }
    }

    #[test]
    fn test_parse_release_tag_and_ordering() {
        let v030_gpui = parse_release_tag("gpui-v0.3.0").unwrap();
        let v030_clean = parse_release_tag("v0.3.0").unwrap();
        let v060 = parse_release_tag("v0.6.0").unwrap();
        let v060_rc = parse_release_tag("v0.6.0-rc.1").unwrap();
        let v060_rc2 = parse_release_tag("gpui-v0.6.0-rc.2+build.7").unwrap();

        assert_eq!(v030_gpui, v030_clean);
        assert_eq!(v030_gpui.display_version(), "0.3.0");
        assert!(v060 > v030_gpui);
        assert!(v060 > v060_rc2);
        assert!(v060_rc2 > v060_rc);
        assert!(v060_rc > v030_gpui);

        assert!(is_newer_version("v0.6.0", "0.3.0"));
        assert!(is_newer_version("gpui-v0.3.1", "0.3.0"));
        assert!(!is_newer_version("gpui-v0.3.0", "0.3.0"));
        assert!(!is_newer_version("v0.2.9", "0.3.0"));

        assert!(parse_release_tag("dev").is_none());
        assert!(parse_release_tag("v1.2").is_none());
        assert!(parse_release_tag("v1.2.3-").is_none());
        assert!(parse_release_tag("nightly").is_none());
    }

    #[test]
    fn test_select_latest_macos_release_ignores_go_only_and_drafts() {
        let releases = vec![
            // Go-TUI-only release with higher version number — MUST be ignored!
            make_release(
                "v0.6.0",
                false,
                false,
                vec![
                    ("sup_darwin_arm64.tar.gz", "https://example.com/go.tar.gz"),
                    ("checksums.txt", "https://example.com/checksums.txt"),
                ],
            ),
            // Draft macOS release — MUST be ignored!
            make_release(
                "v0.9.0",
                false,
                true,
                vec![
                    ("Sup-0.9.0-macos-arm64.zip", "https://example.com/090.zip"),
                    ("SHA256SUMS.txt", "https://example.com/090-sums.txt"),
                ],
            ),
            // Missing SHA256SUMS.txt — MUST be ignored!
            make_release(
                "v0.8.0",
                false,
                false,
                vec![("Sup-0.8.0-macos-arm64.zip", "https://example.com/080.zip")],
            ),
            // Current gpui prerelease — valid!
            make_release(
                "gpui-v0.3.0",
                true,
                false,
                vec![
                    ("Sup-0.3.0-macos-arm64.zip", "https://example.com/030.zip"),
                    ("SHA256SUMS.txt", "https://example.com/030-sums.txt"),
                ],
            ),
        ];

        let picked =
            select_latest_macos_release(&releases, "arm64").expect("should pick gpui-v0.3.0");
        assert_eq!(picked.tag, "gpui-v0.3.0");
        assert_eq!(picked.version, "0.3.0");
        assert_eq!(picked.zip_asset_name, "Sup-0.3.0-macos-arm64.zip");

        // Now add a future clean `v0.7.0` release that DOES have a macOS zip + SHA256SUMS.txt.
        let mut with_v070 = releases;
        with_v070.push(make_release(
            "v0.7.0",
            false,
            false,
            vec![
                (
                    "Sup-0.7.0-macos-universal.zip",
                    "https://example.com/070-uni.zip",
                ),
                ("SHA256SUMS.txt", "https://example.com/070-sums.txt"),
            ],
        ));
        let picked2 = select_latest_macos_release(&with_v070, "arm64").expect("should pick v0.7.0");
        assert_eq!(picked2.tag, "v0.7.0");
        assert_eq!(picked2.version, "0.7.0");
        assert_eq!(picked2.zip_asset_name, "Sup-0.7.0-macos-universal.zip");

        // Wrong arch with no universal fallback returns None when only arm64 exists.
        let arm_only = vec![make_release(
            "gpui-v0.3.0",
            true,
            false,
            vec![
                ("Sup-0.3.0-macos-arm64.zip", "https://example.com/030.zip"),
                ("SHA256SUMS.txt", "https://example.com/030-sums.txt"),
            ],
        )];
        assert!(select_latest_macos_release(&arm_only, "x86_64").is_none());
    }

    #[test]
    fn test_sha256sums_parsing_and_file_verification() {
        let sums = "\
97620190284984a284d1b51892542fbfc58a4470a557aa9fee14d98d32dc9c90  Sup-0.3.0-macos-arm64.dmg
659d026c878d90e9d267926a40753224bf964cfbd9f08562c4a2f5352abe70d5  Sup-0.3.0-macos-arm64.zip
b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9 *./hello.bin
";
        assert_eq!(
            parse_sha256sums(sums, "Sup-0.3.0-macos-arm64.zip").as_deref(),
            Some("659d026c878d90e9d267926a40753224bf964cfbd9f08562c4a2f5352abe70d5")
        );
        assert_eq!(
            parse_sha256sums(sums, "hello.bin").as_deref(),
            Some("b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9")
        );
        assert!(parse_sha256sums(sums, "missing.zip").is_none());

        let tmp = unique_temp_dir("sha256");
        let file = tmp.join("hello.bin");
        fs::write(&file, b"hello world").unwrap();
        let expected = parse_sha256sums(sums, "hello.bin").unwrap();
        verify_sha256_file(&file, &expected).expect("matching digest should pass");
        assert!(verify_sha256_file(&file, &"0".repeat(64)).is_err());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_codesign_parsing_and_team_id_policy() {
        let signed_stderr = "\
Executable=/Applications/Sup.app/Contents/MacOS/sup-gpui
Identifier=com.superultra.sup
Format=app bundle with Mach-O thin (arm64)
TeamIdentifier=XDP69BYUP9
";
        let adhoc_stderr = "\
Identifier=com.superultra.sup
TeamIdentifier=not set
";
        let other_stderr = "\
Identifier=com.superultra.sup
TeamIdentifier=EVIL999999
";
        let signed = parse_codesign_info(signed_stderr);
        let adhoc = parse_codesign_info(adhoc_stderr);
        let other = parse_codesign_info(other_stderr);

        assert_eq!(signed.team_id.as_deref(), Some("XDP69BYUP9"));
        assert_eq!(signed.identifier.as_deref(), Some("com.superultra.sup"));
        assert_eq!(adhoc.team_id, None);

        // Signed running -> matching signed staged passes.
        assert!(validate_codesign_match(&signed, &signed, OFFICIAL_TEAM_ID).is_ok());
        // Signed running -> mismatched Team ID fails.
        assert!(validate_codesign_match(&signed, &other, OFFICIAL_TEAM_ID).is_err());
        // Signed running -> ad-hoc/unsigned staged fails.
        assert!(validate_codesign_match(&signed, &adhoc, OFFICIAL_TEAM_ID).is_err());
        // Ad-hoc running -> official signed staged passes; arbitrary other Team ID fails.
        assert!(validate_codesign_match(&adhoc, &signed, OFFICIAL_TEAM_ID).is_ok());
        assert!(validate_codesign_match(&adhoc, &other, OFFICIAL_TEAM_ID).is_err());
        assert!(validate_codesign_match(&adhoc, &adhoc, OFFICIAL_TEAM_ID).is_err());
    }

    #[test]
    fn test_24h_throttle_and_per_version_dismissal() {
        let tmp = unique_temp_dir("throttle");
        let cache_path = tmp.join("macos-update-check.json");
        let t0 = Utc::now();

        let rel_040 = ReleaseInfo {
            tag: "v0.4.0".into(),
            version: "0.4.0".into(),
            name: "Sup 0.4.0".into(),
            html_url: "https://github.com/superultrainc/sup/releases/tag/v0.4.0".into(),
            notes: "Faster diff".into(),
            published_at: Some(t0),
            zip_asset_name: "Sup-0.4.0-macos-arm64.zip".into(),
            zip_download_url: "https://example.com/040.zip".into(),
            zip_size: 6_000_000,
            checksums_download_url: "https://example.com/sums.txt".into(),
        };

        // 1. First call fetches and returns v0.4.0.
        let mut fetches = 0usize;
        let r1 = check_for_update_throttled(&cache_path, t0, "0.3.0", || {
            fetches += 1;
            Ok(Some(rel_040.clone()))
        });
        assert_eq!(fetches, 1);
        assert_eq!(r1.as_ref().map(|r| r.version.as_str()), Some("0.4.0"));

        // 2. Second call 2 hours later uses cache without calling fetch.
        let t1 = t0 + chrono::Duration::hours(2);
        let r2 = check_for_update_throttled(&cache_path, t1, "0.3.0", || {
            fetches += 1;
            Ok(None)
        });
        assert_eq!(fetches, 1);
        assert_eq!(r2.as_ref().map(|r| r.version.as_str()), Some("0.4.0"));

        // 3. Dismiss v0.4.0 — suppressed while v0.4.0 is latest.
        dismiss_update_version(&cache_path, "0.4.0");
        let r3 = check_for_update_throttled(&cache_path, t1, "0.3.0", || {
            fetches += 1;
            Ok(Some(rel_040.clone()))
        });
        assert_eq!(fetches, 1);
        assert!(r3.is_none());

        // 4. After 25 hours, fetch runs again; a newer v0.5.0 un-suppresses the indicator!
        let mut rel_050 = rel_040.clone();
        rel_050.tag = "v0.5.0".into();
        rel_050.version = "0.5.0".into();
        let t2 = t0 + chrono::Duration::hours(25);
        let r4 = check_for_update_throttled(&cache_path, t2, "0.3.0", || {
            fetches += 1;
            Ok(Some(rel_050.clone()))
        });
        assert_eq!(fetches, 2);
        assert_eq!(r4.as_ref().map(|r| r.version.as_str()), Some("0.5.0"));

        // 5. Offline failure records timestamp so immediate retry is throttled.
        let cache_err = tmp.join("err-check.json");
        let mut err_fetches = 0usize;
        assert!(
            check_for_update_throttled(&cache_err, t0, "0.3.0", || {
                err_fetches += 1;
                bail!("offline")
            })
            .is_none()
        );
        assert!(
            check_for_update_throttled(
                &cache_err,
                t0 + chrono::Duration::minutes(5),
                "0.3.0",
                || {
                    err_fetches += 1;
                    Ok(Some(rel_050.clone()))
                }
            )
            .is_none()
        );
        assert_eq!(err_fetches, 1);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_app_bundle_detection_and_plist_version() {
        assert_eq!(
            app_bundle_from_exe(Path::new("/Applications/Sup.app/Contents/MacOS/sup-gpui")),
            Some(PathBuf::from("/Applications/Sup.app"))
        );
        assert_eq!(
            app_bundle_from_exe(Path::new(
                "/Users/duck/Development/sup/target/release/sup-gpui"
            )),
            None
        );

        let dev_err = check_install_target_from_exe(Path::new(
            "/Users/duck/Development/sup/target/release/sup-gpui",
        ))
        .unwrap_err();
        assert!(matches!(dev_err, TargetIssue::NotAppBundle { .. }));

        let tmp = unique_temp_dir("plist");
        let app = tmp.join("Sup.app");
        fs::create_dir_all(app.join("Contents")).unwrap();
        fs::write(
            app.join("Contents").join("Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleShortVersionString</key>
  <string>0.2.5</string>
</dict></plist>"#,
        )
        .unwrap();
        assert_eq!(read_bundle_version(&app).as_deref(), Some("0.2.5"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_staging_atomic_swap_and_readonly_dir() {
        let tmp = unique_temp_dir("swap");
        let target = tmp.join("Sup.app");
        fs::create_dir_all(target.join("Contents/MacOS")).unwrap();
        fs::write(target.join("Contents/Info.plist"), "old-0.2.0").unwrap();
        fs::write(target.join("Contents/MacOS/sup-gpui"), "old-bin").unwrap();

        {
            let staging = StagingDirGuard::create_in(&tmp).unwrap();
            let staged = staging.path().join("unpacked/Sup.app");
            fs::create_dir_all(staged.join("Contents/MacOS")).unwrap();
            fs::write(staged.join("Contents/Info.plist"), "new-0.3.0").unwrap();
            fs::write(staged.join("Contents/MacOS/sup-gpui"), "new-bin").unwrap();

            swap_app_bundle(&target, &staged).expect("atomic swap should succeed");
            // Staged path now holds the old bundle and will be removed when `staging` drops.
            assert_eq!(
                fs::read_to_string(staged.join("Contents/Info.plist")).unwrap(),
                "old-0.2.0"
            );
        }

        // Target now has the new bundle, and no leftover `.sup-update-*` dirs remain.
        assert_eq!(
            fs::read_to_string(target.join("Contents/Info.plist")).unwrap(),
            "new-0.3.0"
        );
        assert_eq!(
            fs::read_to_string(target.join("Contents/MacOS/sup-gpui")).unwrap(),
            "new-bin"
        );
        let leftovers: Vec<_> = fs::read_dir(&tmp)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".sup-update-"))
            .collect();
        assert!(leftovers.is_empty(), "staging dir should be cleaned up");

        // Verify read-only parent directory is caught cleanly before downloading.
        let ro_dir = tmp.join("readonly-apps");
        let ro_app = ro_dir.join("Sup.app");
        fs::create_dir_all(ro_app.join("Contents/MacOS")).unwrap();
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();
        let ro_res = check_install_target_bundle(&ro_app);
        // Restore permissions before cleanup even if assertion fails.
        let _ = fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755));
        assert!(matches!(
            ro_res,
            Err(TargetIssue::ReadOnlyInstallDir { .. })
        ));

        let _ = fs::remove_dir_all(&tmp);
    }

    /// End-to-end test against real `superultrainc/sup` GitHub Releases using an isolated temp-dir
    /// mock `Sup.app` stamped with `0.2.0`. Run manually with:
    /// `cargo test test_e2e_real_github_release_into_temp_mock_app -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn test_e2e_real_github_release_into_temp_mock_app() {
        let tmp = unique_temp_dir("e2e-real");
        let mock_app = tmp.join("Sup.app");
        fs::create_dir_all(mock_app.join("Contents/MacOS")).unwrap();
        fs::write(
            mock_app.join("Contents/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key>
  <string>com.superultra.sup</string>
  <key>CFBundleShortVersionString</key>
  <string>0.2.0</string>
  <key>CFBundleVersion</key>
  <string>0.2.0</string>
</dict></plist>"#,
        )
        .unwrap();
        fs::write(
            mock_app.join("Contents/MacOS/sup-gpui"),
            b"#!/bin/sh\necho old\n",
        )
        .unwrap();
        fs::set_permissions(
            mock_app.join("Contents/MacOS/sup-gpui"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();

        let before_ver = read_bundle_version(&mock_app).expect("mock plist version");
        assert_eq!(before_ver, "0.2.0");

        let token = cached_gh_token_optional();
        let release = fetch_latest_macos_release(
            DEFAULT_GITHUB_API,
            SUP_REPO_SLUG,
            current_macos_arch(),
            token.as_deref(),
        )
        .expect("GitHub Releases API call should succeed")
        .expect("should discover a macOS release with Sup-*-macos-*.zip");

        println!(
            "Discovered release: tag={} version={} asset={} ({} bytes)",
            release.tag, release.version, release.zip_asset_name, release.zip_size
        );
        assert!(
            is_newer_version(&release.version, &before_ver),
            "release {} should be newer than mock {}",
            release.version,
            before_ver
        );

        let cancel = AtomicBool::new(false);
        let mut stages = Vec::new();
        download_and_install_to_bundle(&release, &mock_app, &cancel, |st| {
            let label = match &st {
                InstallStage::FetchingChecksums => "FetchingChecksums",
                InstallStage::Downloading { .. } => "Downloading",
                InstallStage::VerifyingChecksum => "VerifyingChecksum",
                InstallStage::Unpacking => "Unpacking",
                InstallStage::VerifyingSignature => "VerifyingSignature",
                InstallStage::Installing => "Installing",
            };
            if stages.last().copied() != Some(label) {
                println!("Stage: {label}");
                stages.push(label);
            }
        })
        .expect("end-to-end download, verify, unpack, and atomic swap should succeed");

        assert_eq!(
            stages,
            vec![
                "FetchingChecksums",
                "Downloading",
                "VerifyingChecksum",
                "Unpacking",
                "VerifyingSignature",
                "Installing",
            ]
        );

        let after_ver = read_bundle_version(&mock_app).expect("updated plist version");
        println!("Mock Sup.app upgraded: {before_ver} -> {after_ver}");
        assert_eq!(after_ver, release.version);

        // Verify installed bundle passes strict codesign and has official Team ID.
        let verify = Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&mock_app)
            .output()
            .unwrap();
        assert!(
            verify.status.success(),
            "installed bundle must pass codesign --verify"
        );
        let cs = inspect_codesign(&mock_app).unwrap();
        assert_eq!(cs.team_id.as_deref(), Some(OFFICIAL_TEAM_ID));
        assert_eq!(cs.identifier.as_deref(), Some(SUP_BUNDLE_ID));

        // Verify zero leftover staging dirs.
        let leftovers: Vec<_> = fs::read_dir(&tmp)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".sup-update-"))
            .collect();
        assert!(leftovers.is_empty(), "no staging leftovers allowed");

        let _ = fs::remove_dir_all(&tmp);
    }
}
