//! Direct GitHub GraphQL and REST client; the token comes from the environment, a saved sign-in, or `gh`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::model::{Actor, Comment, PR, PrDetail, Pull, Repository, null_as_default};
use crate::openarg::slug_from_remote;

pub const DEFAULT_GITHUB_API: &str = "https://api.github.com";
/// Public OAuth App Client ID for RFC 8628 GitHub Device Flow (no client secret).
pub const GITHUB_OAUTH_CLIENT_ID: &str = "Ov23liYj10DkyfUevqXZ";

const PR_ROW_FIELDS: &str = r#"number title headRefName headRefOid updatedAt isDraft additions deletions
	author { login } reviewDecision isInMergeQueue autoMergeRequest { enabledAt }
	reviewRequests(first: 5) { totalCount nodes { requestedReviewer { ... on User { login } ... on Team { name } } } }
	reviews(last: 5) { nodes { author { login } state } }"#;

const PR_DETAIL_QUERY: &str = r#"{
	repository(owner: __OWNER__, name: __NAME__) {
		pullRequest(number: __NUMBER__) {
			title body bodyHTML url state isDraft createdAt
			author { login }
			baseRefName headRefName additions deletions changedFiles reviewDecision mergeable
			id isCrossRepository headRefOid updatedAt mergeStateStatus viewerCanMergeAsAdmin
			autoMergeRequest { mergeMethod }
			repository { mergeCommitAllowed squashMergeAllowed rebaseMergeAllowed viewerDefaultMergeMethod viewerPermission }
			baseRef {
				rules(first: 50) { nodes { type parameters { ... on PullRequestParameters { allowedMergeMethods } } } }
				branchProtectionRule { requiresLinearHistory }
			}
			labels(first: 20) { nodes { name color } }
			assignees(first: 10) { nodes { login } }
			allCommits: commits(first: 100) { nodes { commit {
				abbreviatedOid messageHeadline committedDate
				author { name user { login } }
				statusCheckRollup { state }
			} } }
			reviewRequests(first: 20) { nodes { requestedReviewer { ... on User { login } ... on Team { name slug } } } }
			files(first: 100) { nodes { path additions deletions } }
			commits(last: 1) { totalCount nodes { commit {
				checkSuites(first: 100, filterBy: { appId: __ACTIONS_APP_ID__ }) { nodes { conclusion workflowRun { databaseId workflow { name } } } }
				statusCheckRollup { state contexts(first: 100) { nodes {
				__typename
				... on CheckRun { name conclusion status checkSuite { workflowRun { workflow { name } } } }
				... on StatusContext { context state }
			} } } } } }
			comments(first: 100) { nodes { author { login } body bodyHTML createdAt } }
			reviews(first: 100) { nodes { author { login } state body bodyHTML submittedAt } }
			reviewThreads(first: 100) { nodes {
				id path line startLine originalLine diffSide isResolved isOutdated
				comments(first: 50) { nodes { author { login } body bodyHTML createdAt diffHunk } }
			} }
		}
	}
}"#;

/// The GitHub Actions app on github.com.
const ACTIONS_APP_ID: &str = "15368";

pub const PR_REFRESH_BATCH: usize = 10;
const SEARCH_PAGE_SIZE: usize = 100;

/// The API root; tests point it at a local server.
fn api_root() -> String {
    #[cfg(test)]
    if let Some(url) = tests::API_ROOT.with_borrow(Clone::clone) {
        return url;
    }
    // Debug builds only, and only to this machine: a test needs a request left in flight.
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var("SUP_TEST_API_ROOT")
        && url.starts_with("http://127.0.0.1:")
    {
        return url;
    }
    DEFAULT_GITHUB_API.to_string()
}

static HTTP_AGENT: OnceLock<ureq::Agent> = OnceLock::new();
static TOKEN: OnceLock<Mutex<String>> = OnceLock::new();

fn agent() -> &'static ureq::Agent {
    HTTP_AGENT.get_or_init(|| {
        let builder = ureq::AgentBuilder::new();
        #[cfg(feature = "native-tls")]
        let builder = builder.tls_connector(std::sync::Arc::new(
            ureq::native_tls::TlsConnector::new().expect("system TLS connector"),
        ));
        builder
            .timeout(Duration::from_secs(30))
            .max_idle_connections(16)
            .max_idle_connections_per_host(12)
            .build()
    })
}

fn token_lock() -> &'static Mutex<String> {
    TOKEN.get_or_init(|| Mutex::new(String::new()))
}

pub fn cache_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let base = std::env::var("XDG_CACHE_HOME")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
                PathBuf::from(home).join(".cache")
            });
        let dir = base.join("sup");
        let _ = fs::create_dir_all(&dir);
        dir
    })
    .clone()
}

fn token_cache_path() -> PathBuf {
    cache_dir().join("token")
}

fn oauth_token_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".config")
        });
    let dir = base.join("sup");
    let _ = fs::create_dir_all(&dir);
    dir.join("oauth_token")
}

fn write_secret_file(path: &PathBuf, value: &str) {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        #[cfg(target_os = "macos")]
        const O_NOFOLLOW: i32 = 0x0100;
        #[cfg(not(target_os = "macos"))]
        const O_NOFOLLOW: i32 = 0x20000;
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut f) = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags(O_NOFOLLOW)
            .mode(0o600)
            .open(path)
        {
            let _ = f.write_all(value.as_bytes());
        }
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = fs::write(path, value);
    }
}

pub fn has_oauth_token() -> bool {
    fs::read_to_string(oauth_token_path())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}

pub fn save_oauth_token(token: &str) {
    let t = token.trim().to_string();
    if t.is_empty() {
        return;
    }
    write_secret_file(&oauth_token_path(), &t);
    *token_lock().lock().unwrap() = t;
}

pub fn sign_out_oauth() {
    let _ = fs::remove_file(oauth_token_path());
    let _ = fs::remove_file(token_cache_path());
    token_lock().lock().unwrap().clear();
}

pub fn load_gh_token() -> Result<String> {
    {
        let guard = token_lock().lock().unwrap();
        if !guard.is_empty() {
            return Ok(guard.clone());
        }
    }
    for key in ["GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(raw) = std::env::var(key) {
            let t = raw.trim().to_string();
            if !t.is_empty() {
                *token_lock().lock().unwrap() = t.clone();
                return Ok(t);
            }
        }
    }
    if let Ok(raw) = fs::read_to_string(oauth_token_path()) {
        let t = raw.trim().to_string();
        if !t.is_empty() {
            *token_lock().lock().unwrap() = t.clone();
            return Ok(t);
        }
    }
    if let Ok(raw) = fs::read_to_string(token_cache_path()) {
        let t = raw.trim().to_string();
        if !t.is_empty() {
            *token_lock().lock().unwrap() = t.clone();
            return Ok(t);
        }
    }
    refresh_gh_token()
}

/// Returns an already-cached GitHub token without spawning `gh auth token` (safe for offline checks).
pub fn cached_gh_token_optional() -> Option<String> {
    {
        let guard = token_lock().lock().unwrap();
        if !guard.is_empty() {
            return Some(guard.clone());
        }
    }
    let raw = fs::read_to_string(token_cache_path()).ok()?;
    let t = raw.trim().to_string();
    if t.is_empty() { None } else { Some(t) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceFlowStart {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DevicePollResult {
    Pending,
    SlowDown(u64),
    Authorized(String),
    Expired,
    Denied,
    Error(String),
}

fn parse_device_start_json(bytes: &[u8]) -> Result<DeviceFlowStart> {
    #[derive(Deserialize)]
    struct Resp {
        #[serde(default)]
        device_code: String,
        #[serde(default)]
        user_code: String,
        #[serde(default)]
        verification_uri: String,
        #[serde(default)]
        expires_in: u64,
        #[serde(default)]
        interval: u64,
        #[serde(default)]
        error: String,
        #[serde(default)]
        error_description: String,
    }
    let r: Resp = serde_json::from_slice(bytes).context("invalid GitHub device code response")?;
    if !r.error.is_empty() {
        let msg = if r.error_description.is_empty() {
            r.error
        } else {
            r.error_description
        };
        bail!("{msg}");
    }
    if r.device_code.is_empty() || r.user_code.is_empty() {
        bail!("GitHub did not return a device code");
    }
    Ok(DeviceFlowStart {
        device_code: r.device_code,
        user_code: r.user_code,
        verification_uri: if r.verification_uri.is_empty() {
            "https://github.com/login/device".to_string()
        } else {
            r.verification_uri
        },
        expires_in: if r.expires_in == 0 { 900 } else { r.expires_in },
        interval: r.interval.max(5),
    })
}

fn parse_device_poll_json(bytes: &[u8]) -> DevicePollResult {
    #[derive(Deserialize)]
    struct Resp {
        #[serde(default)]
        access_token: String,
        #[serde(default)]
        error: String,
        #[serde(default)]
        error_description: String,
        #[serde(default)]
        interval: u64,
    }
    let Ok(r) = serde_json::from_slice::<Resp>(bytes) else {
        return DevicePollResult::Error("invalid response from GitHub".to_string());
    };
    if !r.access_token.is_empty() {
        return DevicePollResult::Authorized(r.access_token);
    }
    match r.error.as_str() {
        "authorization_pending" => DevicePollResult::Pending,
        "slow_down" => DevicePollResult::SlowDown(r.interval.max(10)),
        "expired_token" => DevicePollResult::Expired,
        "access_denied" => DevicePollResult::Denied,
        "" => DevicePollResult::Pending,
        other => {
            let msg = if r.error_description.is_empty() {
                other.to_string()
            } else {
                r.error_description
            };
            DevicePollResult::Error(msg)
        }
    }
}

pub fn start_device_flow() -> Result<DeviceFlowStart> {
    let resp = agent()
        .post("https://github.com/login/device/code")
        .set("Accept", "application/json")
        .send_form(&[
            ("client_id", GITHUB_OAUTH_CLIENT_ID),
            ("scope", "repo read:org"),
        ]);
    let mut bytes = Vec::new();
    match resp {
        Ok(r) => {
            r.into_reader().read_to_end(&mut bytes)?;
        }
        Err(ureq::Error::Status(status, r)) => {
            let _ = r.into_reader().read_to_end(&mut bytes);
            if let Ok(parsed) = parse_device_start_json(&bytes) {
                return Ok(parsed);
            }
            bail!("GitHub sign-in request failed (HTTP {status})");
        }
        Err(e) => bail!("Could not reach GitHub: {e}"),
    }
    parse_device_start_json(&bytes)
}

pub fn poll_device_flow(device_code: &str) -> DevicePollResult {
    let resp = agent()
        .post("https://github.com/login/oauth/access_token")
        .set("Accept", "application/json")
        .send_form(&[
            ("client_id", GITHUB_OAUTH_CLIENT_ID),
            ("device_code", device_code),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ]);
    let mut bytes = Vec::new();
    match resp {
        Ok(r) => {
            if let Err(e) = r.into_reader().read_to_end(&mut bytes) {
                return DevicePollResult::Error(format!("read failed: {e}"));
            }
        }
        Err(ureq::Error::Status(_, r)) => {
            let _ = r.into_reader().read_to_end(&mut bytes);
        }
        Err(e) => return DevicePollResult::Error(format!("network error: {e}")),
    }
    let res = parse_device_poll_json(&bytes);
    if let DevicePollResult::Authorized(ref token) = res {
        save_oauth_token(token);
    }
    res
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GhAuthProblem {
    CliMissing,
    NotAuthenticated,
}

/// Classifies a top-level load error as a GitHub CLI install or auth issue so the
/// UI can render guided setup steps instead of a raw error line.
pub fn classify_gh_error(err: &str) -> Option<GhAuthProblem> {
    let lower = err.to_ascii_lowercase();
    if lower.contains("gh cli not installed")
        || lower.contains("failed to run `gh auth token`")
        || lower.contains("no such file or directory")
    {
        return Some(GhAuthProblem::CliMissing);
    }
    if lower.contains("not signed in to github")
        || lower.contains("failed to read gh auth token")
        || lower.contains("empty token from `gh auth token`")
        || lower.contains("gh auth login")
        || lower.contains("not logged into any github hosts")
    {
        return Some(GhAuthProblem::NotAuthenticated);
    }
    None
}

pub fn refresh_gh_token() -> Result<String> {
    let out = match Command::new("gh").args(["auth", "token"]).output() {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!(
                "gh CLI not installed — install GitHub CLI (`brew install gh`) and run `gh auth login`"
            );
        }
        Err(e) => return Err(e).context("failed to run `gh auth token`"),
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if stderr.is_empty() {
            bail!("not signed in to GitHub CLI — run `gh auth login`");
        }
        bail!("not signed in to GitHub CLI ({stderr}) — run `gh auth login`");
    }
    let t = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if t.is_empty() {
        bail!("not signed in to GitHub CLI — empty token from `gh auth token`");
    }
    *token_lock().lock().unwrap() = t.clone();
    let path = token_cache_path();
    let _ = fs::write(&path, &t);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(t)
}

/// Forgets `bad`, which GitHub rejected. A saved token that isn't `bad` stays,
/// so an expired `GH_TOKEN` doesn't sign the desktop app out.
pub fn invalidate_gh_token(bad: &str) {
    for path in [token_cache_path(), oauth_token_path()] {
        if fs::read_to_string(&path).is_ok_and(|t| t.trim() == bad) {
            let _ = fs::remove_file(path);
        }
    }
    let mut token = token_lock().lock().unwrap();
    if *token == bad {
        token.clear();
    }
}

pub fn is_control(c: char) -> bool {
    let code = c as u32;
    (code < 0x20 && c != '\n' && c != '\r' && c != '\t') || (0x7f..=0x9f).contains(&code)
}

pub fn strip_controls(s: &str) -> String {
    let b = s.as_bytes();
    let (blocks, _) = b.as_chunks::<16>();
    let clean = blocks
        .iter()
        .take_while(|block| suspects(block) == 0)
        .count()
        * 16;
    if !b[clean..].iter().any(|&b| is_suspect(b)) {
        return s.to_string();
    }
    let out = compact(b, clean);
    // SAFETY: `compact` drops only whole characters of `s`.
    unsafe { String::from_utf8_unchecked(out) }
}

/// `b` without its control characters, in one pass that never restarts a search, so
/// text dense with them costs no more than clean text. `b[..clean]` has none.
fn compact(b: &[u8], clean: usize) -> Vec<u8> {
    const ALL: u64 = 0x1111_1111_1111_1111;
    let mut out = vec![0; b.len()];
    out[..clean].copy_from_slice(&b[..clean]);
    let (mut at, mut len) = (clean, clean);
    // Set when the last block ended with the first byte of a C1 pair.
    let mut carry = 0;
    while at + 17 <= b.len() {
        let window: &[u8; 17] = b[at..at + 17].try_into().expect("17 bytes");
        let (single, pair) = control_masks(window);
        let drop = single | pair | (pair << 4) | carry;
        carry = pair >> 60;
        if drop == 0 {
            out[len..len + 16].copy_from_slice(&window[..16]);
            len += 16;
        } else if drop != ALL {
            // `len <= at`, so there is room for all 16.
            let to: &mut [u8; 16] = (&mut out[len..len + 16]).try_into().expect("16 bytes");
            let mut kept = 0;
            for (i, &byte) in window[..16].iter().enumerate() {
                to[kept & 15] = byte;
                kept += usize::from((drop >> (4 * i)) & 1 == 0);
            }
            len += kept;
        }
        at += 16;
    }
    at += carry as usize;
    while at < b.len() {
        match b[at] {
            0xc2 if b.get(at + 1).is_some_and(|b| (0x80..=0x9f).contains(b)) => at += 2,
            c => {
                if c == 0xc2 || !is_suspect(c) {
                    out[len] = c;
                    len += 1;
                }
                at += 1;
            }
        }
    }
    out.truncate(len);
    out
}

/// For the first 16 bytes, a bit at `4 * index` for each one-byte control and for
/// each first byte of a C1 pair.
#[inline]
#[cfg(target_arch = "aarch64")]
fn control_masks(window: &[u8; 17]) -> (u64, u64) {
    use std::arch::aarch64::*;
    // SAFETY: NEON is part of every aarch64 target, and both loads stay inside `window`.
    unsafe {
        let x = vld1q_u8(window.as_ptr());
        let y = vld1q_u8(window.as_ptr().add(1));
        let is = |c| vceqq_u8(x, vdupq_n_u8(c));
        let kept = vorrq_u8(vorrq_u8(is(b'\n'), is(b'\r')), is(b'\t'));
        let c0 = vbicq_u8(vcltq_u8(x, vdupq_n_u8(0x20)), kept);
        // 0x80..=0x9f, as one unsigned comparison.
        let c1_tail = vcltq_u8(vsubq_u8(y, vdupq_n_u8(0x80)), vdupq_n_u8(0x20));
        let nibbles = |v| {
            let narrowed = vshrn_n_u16::<4>(vreinterpretq_u16_u8(v));
            vget_lane_u64::<0>(vreinterpret_u64_u8(narrowed)) & 0x1111_1111_1111_1111
        };
        (
            nibbles(vorrq_u8(c0, is(0x7f))),
            nibbles(vandq_u8(is(0xc2), c1_tail)),
        )
    }
}

#[inline]
#[cfg(not(target_arch = "aarch64"))]
fn control_masks(window: &[u8; 17]) -> (u64, u64) {
    (0..16).fold((0, 0), |(single, pair), i| {
        let (x, y) = (window[i], window[i + 1]);
        let one = is_suspect(x) && x != 0xc2;
        let two = x == 0xc2 && (0x80..=0x9f).contains(&y);
        (
            single | (u64::from(one) << (4 * i)),
            pair | (u64::from(two) << (4 * i)),
        )
    })
}

/// Whether `b` is, or may begin, a character `is_control` drops.
#[inline]
fn is_suspect(b: u8) -> bool {
    ((b < 0x20) & (b != b'\n') & (b != b'\r') & (b != b'\t')) | (b == 0x7f) | (b == 0xc2)
}

/// One bit per suspect byte of `block`, at bit `4 * index`.
#[inline]
#[cfg(target_arch = "aarch64")]
fn suspects(block: &[u8; 16]) -> u64 {
    use std::arch::aarch64::*;
    // SAFETY: NEON is part of every aarch64 target, and the load reads exactly `block`.
    unsafe {
        let v = vld1q_u8(block.as_ptr());
        let eq = |c| vceqq_u8(v, vdupq_n_u8(c));
        let kept = vorrq_u8(vorrq_u8(eq(b'\n'), eq(b'\r')), eq(b'\t'));
        let c0 = vbicq_u8(vcltq_u8(v, vdupq_n_u8(0x20)), kept);
        let hit = vorrq_u8(c0, vorrq_u8(eq(0x7f), eq(0xc2)));
        // Narrowing each 16-bit lane by 4 leaves a nibble per byte.
        let nibbles = vshrn_n_u16::<4>(vreinterpretq_u16_u8(hit));
        vget_lane_u64::<0>(vreinterpret_u64_u8(nibbles)) & 0x1111_1111_1111_1111
    }
}

#[inline]
#[cfg(not(target_arch = "aarch64"))]
fn suspects(block: &[u8; 16]) -> u64 {
    block
        .iter()
        .enumerate()
        .fold(0, |m, (i, &b)| m | (u64::from(is_suspect(b)) << (4 * i)))
}

/// Decodes JSON bytes, checking UTF-8 once up front instead of string by string.
pub fn decode_json<'a, T: Deserialize<'a>>(data: &'a [u8]) -> serde_json::Result<T> {
    match std::str::from_utf8(data) {
        Ok(text) => serde_json::from_str(text),
        // Let serde report where the bytes go wrong.
        Err(_) => serde_json::from_slice(data),
    }
}

/// Drops terminal control characters (ESC, BEL, C1...) from a JSON reply, raw or
/// escaped (`\u`, `\b`, `\f`), while keeping `\n`, `\r`, `\t`.
pub fn strip_json_controls(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    // `b[kept..]` is not yet copied, so long clean runs go out in one memcpy.
    let mut kept = 0;
    let mut visit = |at: usize| {
        if at >= kept {
            let drop = dropped_at(b, at);
            if drop > 0 {
                out.extend_from_slice(&b[kept..at]);
                kept = at + drop;
            }
        }
    };
    // Only `\u`, `\b`, `\f`, DEL and a C1 pair can be dropped. Looking for the pairs, the many
    // `\n` and `\"` of a reply cost nothing.
    let mut at = 0;
    while at + 65 <= b.len() {
        let window: &[u8; 65] = b[at..at + 65].try_into().expect("65 bytes");
        json_suspects(window, |i| visit(at + i));
        at += 64;
    }
    (at..b.len()).for_each(&mut visit);
    out.extend_from_slice(&b[kept..]);
    out
}

/// How many bytes to drop at `at`: a control character starting there, unless a
/// backslash escapes its first byte.
fn dropped_at(b: &[u8], at: usize) -> usize {
    let drop = match b[at] {
        // JSON's short forms of backspace and form feed.
        b'\\' if matches!(b.get(at + 1), Some(b'b' | b'f')) => 2,
        b'\\'
            if b.get(at + 1) == Some(&b'u')
                && at + 6 <= b.len()
                && std::str::from_utf8(&b[at + 2..at + 6])
                    .ok()
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .and_then(char::from_u32)
                    .is_some_and(is_control) =>
        {
            6
        }
        0x7f => 1,
        0xc2 if b.get(at + 1).is_some_and(|b| (0x80..=0x9f).contains(b)) => 2,
        _ => 0,
    };
    // An odd run of backslashes before it means this byte is the escaped one.
    if drop > 0 && b[..at].iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 1 {
        0
    } else {
        drop
    }
}

/// Calls `visit` with each of the first 64 positions that starts `\u`, `\b` or `\f`,
/// is DEL, or starts a C1 pair.
#[inline]
#[cfg(target_arch = "aarch64")]
fn json_suspects(window: &[u8; 65], mut visit: impl FnMut(usize)) {
    use std::arch::aarch64::*;
    // SAFETY: NEON is part of every aarch64 target, and every load stays inside `window`.
    unsafe {
        let hits = [0, 16, 32, 48].map(|at| {
            let x = vld1q_u8(window.as_ptr().add(at));
            let y = vld1q_u8(window.as_ptr().add(at + 1));
            let is = |v, c| vceqq_u8(v, vdupq_n_u8(c));
            let letter = vorrq_u8(is(y, b'u'), vorrq_u8(is(y, b'b'), is(y, b'f')));
            let escape = vandq_u8(is(x, b'\\'), letter);
            let lead = vandq_u8(is(x, 0xc2), vcltq_u8(y, vdupq_n_u8(0xa0)));
            vorrq_u8(escape, vorrq_u8(is(x, 0x7f), lead))
        });
        let any = vorrq_u8(vorrq_u8(hits[0], hits[1]), vorrq_u8(hits[2], hits[3]));
        if vmaxvq_u8(any) == 0 {
            return;
        }
        for (n, hit) in hits.into_iter().enumerate() {
            // Narrowing each 16-bit lane by 4 leaves a nibble per byte.
            let nibbles = vshrn_n_u16::<4>(vreinterpretq_u16_u8(hit));
            let mut mask = vget_lane_u64::<0>(vreinterpret_u64_u8(nibbles)) & 0x1111_1111_1111_1111;
            while mask != 0 {
                visit(n * 16 + mask.trailing_zeros() as usize / 4);
                mask &= mask - 1;
            }
        }
    }
}

#[inline]
#[cfg(not(target_arch = "aarch64"))]
fn json_suspects(window: &[u8; 65], mut visit: impl FnMut(usize)) {
    for i in 0..64 {
        let (x, y) = (window[i], window[i + 1]);
        if (x == b'\\' && matches!(y, b'u' | b'b' | b'f')) || x == 0x7f || (x == 0xc2 && y < 0xa0) {
            visit(i);
        }
    }
}

fn graphql_post_once(query: &str, token: &str) -> Result<(u16, Vec<u8>)> {
    let url = format!("{}/graphql", api_root());
    let body = json!({ "query": query });
    let resp = agent()
        .post(&url)
        .set("Authorization", &format!("Bearer {token}"))
        .set("Content-Type", "application/json")
        .set("Accept", "application/json")
        .send_json(body);

    match resp {
        Ok(r) => {
            let status = r.status();
            let mut bytes = Vec::new();
            r.into_reader().read_to_end(&mut bytes)?;
            Ok((status, strip_json_controls(&bytes)))
        }
        Err(ureq::Error::Status(status, r)) => {
            let mut bytes = Vec::new();
            let _ = r.into_reader().read_to_end(&mut bytes);
            Ok((status, strip_json_controls(&bytes)))
        }
        Err(e) => Err(anyhow!("graphql request failed: {e}")),
    }
}

pub fn graphql_post(query: &str) -> Result<Vec<u8>> {
    let token = load_gh_token()?;
    let (mut status, mut data) = graphql_post_once(query, &token)?;
    if status == 401 {
        invalidate_gh_token(&token);
        let fresh = refresh_gh_token().context("auth refresh failed")?;
        let res = graphql_post_once(query, &fresh)?;
        status = res.0;
        data = res.1;
    }
    if status >= 400 {
        bail!(
            "graphql {status}: {}",
            String::from_utf8_lossy(&data).trim()
        );
    }
    Ok(data)
}

pub fn graphql_errors(data: &[u8]) -> Result<()> {
    #[derive(Deserialize)]
    struct ErrItem {
        #[serde(default)]
        message: String,
    }
    #[derive(Deserialize)]
    struct Resp {
        #[serde(default)]
        errors: Vec<ErrItem>,
    }
    if let Ok(r) = serde_json::from_slice::<Resp>(data)
        && let Some(first) = r.errors.first()
        && !first.message.is_empty()
    {
        bail!("{}", first.message);
    }
    Ok(())
}

fn api_error(status: u16, data: &[u8]) -> anyhow::Error {
    #[derive(Deserialize)]
    struct Detail {
        #[serde(default)]
        message: String,
    }
    #[derive(Deserialize)]
    struct ErrBody {
        #[serde(default)]
        message: String,
        #[serde(default)]
        errors: Vec<Detail>,
    }
    if let Ok(e) = serde_json::from_slice::<ErrBody>(data)
        && !e.message.is_empty()
    {
        let mut parts = vec![e.message];
        for d in e.errors {
            if !d.message.is_empty() {
                parts.push(d.message);
            }
        }
        return anyhow!("{}", parts.join(": "));
    }
    anyhow!("GitHub API {status}")
}

fn github_rest_once(
    method: &str,
    path: &str,
    body: Option<&serde_json::Value>,
    token: &str,
) -> Result<(u16, Vec<u8>)> {
    let url = format!("{}{path}", api_root());
    let mut req = agent()
        .request(method, &url)
        .set("Authorization", &format!("Bearer {token}"))
        .set("Accept", "application/vnd.github+json")
        .set(
            "X-GitHub-Api-Version",
            if path.contains("/merge-async") {
                "2026-03-10"
            } else {
                "2022-11-28"
            },
        );
    let resp = if let Some(b) = body {
        req = req.set("Content-Type", "application/json");
        req.send_json(b.clone())
    } else {
        if matches!(method, "PUT" | "POST") {
            req = req.set("Content-Length", "0");
        }
        req.call()
    };
    match resp {
        Ok(r) => {
            let status = r.status();
            let mut bytes = Vec::new();
            r.into_reader().read_to_end(&mut bytes)?;
            Ok((status, strip_json_controls(&bytes)))
        }
        Err(ureq::Error::Status(status, r)) => {
            let mut bytes = Vec::new();
            let _ = r.into_reader().read_to_end(&mut bytes);
            Ok((status, strip_json_controls(&bytes)))
        }
        Err(e) => Err(anyhow!("REST {method} {path} failed: {e}")),
    }
}

pub fn github_rest(method: &str, path: &str, body: Option<&serde_json::Value>) -> Result<Vec<u8>> {
    let token = load_gh_token()?;
    let (mut status, mut data) = github_rest_once(method, path, body, &token)?;
    if status == 401 {
        invalidate_gh_token(&token);
        let fresh = refresh_gh_token().context("auth refresh failed")?;
        let res = github_rest_once(method, path, body, &fresh)?;
        status = res.0;
        data = res.1;
    }
    if status >= 400 {
        return Err(api_error(status, &data));
    }
    Ok(data)
}

pub const SUP_REPO_SLUG: &str = "superultrainc/sup";
pub const SUP_REPO_URL: &str = "https://github.com/superultrainc/sup";

/// Creates a GitHub issue in `superultrainc/sup` using the authenticated user's GitHub token.
pub fn create_sup_feedback_issue(
    app_version: &str,
    category: &str,
    title: &str,
    details: &str,
) -> Result<(u64, String)> {
    let trimmed_title = title.trim();
    if trimmed_title.is_empty() {
        bail!("Please enter a short summary");
    }
    let full_title = if trimmed_title.starts_with('[') {
        trimmed_title.to_string()
    } else {
        format!("[{category}] {trimmed_title}")
    };
    let details_trimmed = details.trim();
    let env_footer = format!(
        "---\n*Submitted from Sup v{} ({} {})*",
        app_version,
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let body = if details_trimmed.is_empty() {
        env_footer
    } else {
        format!("{details_trimmed}\n\n{env_footer}")
    };
    let payload = json!({
        "title": full_title,
        "body": body,
    });
    let path = format!("/repos/{SUP_REPO_SLUG}/issues");
    let raw = github_rest("POST", &path, Some(&payload))?;
    #[derive(Deserialize)]
    struct CreatedIssue {
        number: u64,
        html_url: String,
    }
    let created: CreatedIssue =
        serde_json::from_slice(&raw).context("failed to parse created GitHub issue")?;
    Ok((created.number, created.html_url))
}

/// Checks whether the authenticated GitHub user has starred `superultrainc/sup`.
pub fn check_sup_starred() -> Result<bool> {
    let token = load_gh_token()?;
    let path = format!("/user/starred/{SUP_REPO_SLUG}");
    let (mut status, _) = github_rest_once("GET", &path, None, &token)?;
    if status == 401 {
        invalidate_gh_token(&token);
        let fresh = refresh_gh_token().context("auth refresh failed")?;
        let res = github_rest_once("GET", &path, None, &fresh)?;
        status = res.0;
    }
    Ok(status == 204)
}

/// Stars `superultrainc/sup` using the authenticated GitHub user's token.
pub fn star_sup_repo() -> Result<()> {
    let path = format!("/user/starred/{SUP_REPO_SLUG}");
    github_rest("PUT", &path, None)?;
    Ok(())
}

pub fn repo_path(pr: &PR) -> String {
    format!(
        "/repos/{}/{}",
        pr.repository.owner.login, pr.repository.name
    )
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MetaCache {
    pub orgs: Vec<String>,
    pub current_user: String,
}

pub fn fetch_viewer() -> Result<(String, Vec<String>)> {
    let out = graphql_post("{ viewer { login organizations(first: 100) { nodes { login } } } }")?;
    graphql_errors(&out)?;
    #[derive(Deserialize)]
    struct OrgNode {
        login: String,
    }
    #[derive(Deserialize)]
    struct Orgs {
        #[serde(default)]
        nodes: Vec<OrgNode>,
    }
    #[derive(Deserialize)]
    struct Viewer {
        #[serde(default)]
        login: String,
        #[serde(default)]
        organizations: Option<Orgs>,
    }
    #[derive(Deserialize)]
    struct Data {
        viewer: Viewer,
    }
    #[derive(Deserialize)]
    struct Resp {
        data: Data,
    }
    let resp: Resp = decode_json(&out)?;
    let orgs = resp
        .data
        .viewer
        .organizations
        .map(|o| o.nodes.into_iter().map(|n| n.login).collect())
        .unwrap_or_default();
    Ok((resp.data.viewer.login, orgs))
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrStub {
    #[serde(deserialize_with = "null_as_default")]
    pub number: i64,
    pub updated_at: Option<DateTime<Utc>>,
    #[serde(deserialize_with = "null_as_default")]
    pub head_ref_oid: String,
    #[serde(deserialize_with = "null_as_default")]
    pub title: String,
    #[serde(deserialize_with = "null_as_default")]
    pub head_ref_name: String,
    #[serde(deserialize_with = "null_as_default")]
    pub is_draft: bool,
    pub author: Option<Actor>,
    #[serde(deserialize_with = "null_as_default")]
    pub repository: Repository,
}

impl PrStub {
    pub fn as_pr(&self) -> PR {
        PR::from(Pull {
            number: self.number,
            updated_at: self.updated_at,
            head_ref_oid: self.head_ref_oid.clone(),
            title: self.title.clone(),
            head_ref_name: self.head_ref_name.clone(),
            is_draft: self.is_draft,
            author: self.author.clone(),
            repository: self.repository.clone(),
            partial: true,
            ..Default::default()
        })
    }
}

pub fn search_shards(orgs: &[String], mine_mode: bool) -> Vec<String> {
    if mine_mode {
        return vec!["involves:@me is:pr is:open".to_string()];
    }
    let mut shards = Vec::new();
    let mut mine = "author:@me is:pr is:open".to_string();
    for o in orgs {
        shards.push(format!("org:{o} is:pr is:open"));
        mine.push_str(&format!(" -org:{o}"));
    }
    // Include open PRs in personal repos regardless of author (e.g. bots, collaborators, other accounts)
    shards.push("user:@me is:pr is:open".to_string());
    mine.push_str(" -user:@me");
    shards.push(mine);
    shards
}

struct SearchPage {
    stubs: Vec<PrStub>,
    issue_count: usize,
    end_cursor: String,
    has_next: bool,
}

fn fetch_search_page(query: &str, after: &str) -> Result<SearchPage> {
    let q_json = serde_json::to_string(query)?;
    let after_arg = if after.is_empty() {
        "null".to_string()
    } else {
        serde_json::to_string(after)?
    };
    let gql = format!(
        r#"{{ search(query: {q_json}, type: ISSUE, first: {SEARCH_PAGE_SIZE}, after: {after_arg}) {{
            issueCount pageInfo {{ endCursor hasNextPage }}
            nodes {{ ... on PullRequest {{ number updatedAt headRefOid title headRefName isDraft author {{ login }} repository {{ name owner {{ login }} }} }} }}
        }} }}"#
    );
    let out = graphql_post(&gql).context("failed to fetch PRs")?;
    graphql_errors(&out).context("failed to fetch PRs")?;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct PageInfo {
        #[serde(default, deserialize_with = "null_as_default")]
        end_cursor: String,
        #[serde(default)]
        has_next_page: bool,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Search {
        #[serde(default)]
        issue_count: usize,
        page_info: PageInfo,
        #[serde(default, deserialize_with = "null_as_default")]
        nodes: Vec<PrStub>,
    }
    #[derive(Deserialize)]
    struct Data {
        search: Option<Search>,
    }
    #[derive(Deserialize)]
    struct Resp {
        data: Data,
    }

    let resp: Resp = decode_json(&out).context("failed to parse PRs")?;
    let Some(s) = resp.data.search else {
        bail!("failed to fetch PRs: no search results in reply");
    };
    let stubs = s.nodes.into_iter().filter(|n| n.number > 0).collect();
    Ok(SearchPage {
        stubs,
        issue_count: s.issue_count,
        end_cursor: s.page_info.end_cursor,
        has_next: s.page_info.has_next_page,
    })
}

/// Discovers open PRs for one search shard, fetching newest-first and oldest-first in parallel.
pub fn discover_shard(query: &str) -> Result<Vec<PrStub>> {
    let q_desc = format!("{query} sort:created-desc");
    let q_asc = format!("{query} sort:created-asc");

    let (desc_res, asc_res) = std::thread::scope(|s| {
        let h1 = s.spawn(|| fetch_search_page(&q_desc, ""));
        let h2 = s.spawn(|| fetch_search_page(&q_asc, ""));
        (h1.join().unwrap(), h2.join().unwrap())
    });

    let desc = desc_res?;
    let mut seen = HashSet::new();
    let mut stubs = Vec::new();
    fn push_unique(seen: &mut HashSet<String>, stubs: &mut Vec<PrStub>, page: Vec<PrStub>) {
        for st in page {
            let k = st.as_pr().key();
            if seen.insert(k) {
                stubs.push(st);
            }
        }
    }

    let issue_count = desc.issue_count;
    let mut has_next = desc.has_next;
    let mut cursor = desc.end_cursor;
    push_unique(&mut seen, &mut stubs, desc.stubs);

    if let Ok(asc) = asc_res {
        push_unique(&mut seen, &mut stubs, asc.stubs);
    }

    while has_next && stubs.len() < issue_count {
        let next = fetch_search_page(&q_desc, &cursor)?;
        has_next = next.has_next;
        cursor = next.end_cursor;
        push_unique(&mut seen, &mut stubs, next.stubs);
    }

    Ok(stubs)
}

/// Fetches full PR row fields for up to `PR_REFRESH_BATCH` PRs in one aliased GraphQL request.
pub fn fetch_pr_batch(prs: &[PR]) -> Result<Vec<PR>> {
    if prs.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = String::from("{");
    for (i, p) in prs.iter().enumerate() {
        let owner = serde_json::to_string(&p.repository.owner.login)?;
        let name = serde_json::to_string(&p.repository.name)?;
        q.push_str(&format!(
            "p{i}: repository(owner: {owner}, name: {name}) {{ pullRequest(number: {}) {{ {PR_ROW_FIELDS} }} }}\n",
            p.number
        ));
    }
    q.push('}');

    let out = graphql_post(&q)?;
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RepoWrap {
        pull_request: Option<PR>,
    }
    #[derive(Deserialize)]
    struct Resp {
        #[serde(default)]
        data: HashMap<String, Option<RepoWrap>>,
    }
    let resp: Resp = decode_json(&out)?;
    let mut updated = Vec::new();
    for (i, p) in prs.iter().enumerate() {
        let key = format!("p{i}");
        if let Some(Some(wrap)) = resp.data.get(&key)
            && let Some(mut u) = wrap.pull_request.clone()
        {
            u.repository = p.repository.clone();
            u.partial = false;
            updated.push(u);
        }
    }
    Ok(updated)
}

pub fn fetch_pr_detail(pr: &PR) -> Result<(PrDetail, Vec<u8>)> {
    let owner = serde_json::to_string(&pr.repository.owner.login)?;
    let name = serde_json::to_string(&pr.repository.name)?;
    let q = PR_DETAIL_QUERY
        .replace("__OWNER__", &owner)
        .replace("__NAME__", &name)
        .replace("__NUMBER__", &pr.number.to_string())
        .replace("__ACTIONS_APP_ID__", ACTIONS_APP_ID);
    let out = graphql_post(&q)?;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RepoWrap {
        pull_request: Option<PrDetail>,
    }
    #[derive(Deserialize)]
    struct Data {
        repository: Option<RepoWrap>,
    }
    #[derive(Deserialize)]
    struct ErrItem {
        #[serde(default)]
        message: String,
    }
    #[derive(Deserialize)]
    struct Resp {
        data: Option<Data>,
        #[serde(default)]
        errors: Vec<ErrItem>,
    }
    let resp: Resp = decode_json(&out).context("failed to parse PR detail")?;
    let detail = resp
        .data
        .and_then(|d| d.repository)
        .and_then(|r| r.pull_request);
    match detail {
        Some(d) => {
            let raw = serde_json::to_vec(&d)?;
            Ok((d, raw))
        }
        None => {
            if let Some(e) = resp.errors.first()
                && !e.message.is_empty()
            {
                bail!("{}", e.message);
            }
            bail!("PR not found");
        }
    }
}

pub fn fetch_pr_patch(pr: &PR) -> Result<String> {
    let url = format!("{}{}/pulls/{}", api_root(), repo_path(pr), pr.number);
    let get = |token: &str| -> Result<(u16, Vec<u8>)> {
        let resp = agent()
            .get(&url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Accept", "application/vnd.github.diff")
            .call();
        match resp {
            Ok(r) => {
                let status = r.status();
                let mut bytes = Vec::new();
                r.into_reader().read_to_end(&mut bytes)?;
                Ok((status, bytes))
            }
            Err(ureq::Error::Status(status, r)) => {
                let mut bytes = Vec::new();
                let _ = r.into_reader().read_to_end(&mut bytes);
                Ok((status, bytes))
            }
            Err(e) => Err(anyhow!("diff fetch failed: {e}")),
        }
    };

    let token = load_gh_token()?;
    let (mut status, mut data) = get(&token)?;
    if status == 401 {
        invalidate_gh_token(&token);
        let fresh = refresh_gh_token().context("auth refresh failed")?;
        let res = get(&fresh)?;
        status = res.0;
        data = res.1;
    }
    if status >= 400 {
        if status == 406 {
            bail!("diff too large for the GitHub API — press o to view it on GitHub");
        }
        bail!("diff {status}: {}", String::from_utf8_lossy(&data).trim());
    }
    Ok(String::from_utf8_lossy(&data).into_owned())
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct FileByteSizes {
    pub before: Option<u64>,
    pub after: Option<u64>,
}

pub fn format_byte_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        let kb = bytes as f64 / 1024.0;
        if kb >= 100.0 {
            format!("{kb:.0} KB")
        } else {
            format!("{kb:.1} KB")
        }
    } else if bytes < 1024 * 1024 * 1024 {
        let mb = bytes as f64 / (1024.0 * 1024.0);
        if mb >= 100.0 {
            format!("{mb:.0} MB")
        } else if mb >= 10.0 {
            format!("{mb:.1} MB")
        } else {
            format!("{mb:.2} MB")
        }
    } else {
        let gb = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        format!("{gb:.2} GB")
    }
}

/// Fetches exact before/after Git blob byte sizes for binary files in one batched GraphQL call.
pub fn fetch_binary_file_sizes(
    pr: &PR,
    base_ref: &str,
    head_ref: &str,
    files: &[(String, String, String, String)], // (key_path, old_path, new_path, status)
) -> Result<std::collections::HashMap<String, FileByteSizes>> {
    let mut out = std::collections::HashMap::new();
    if files.is_empty() {
        return Ok(out);
    }

    let owner_q = serde_json::to_string(&pr.repository.owner.login)?;
    let repo_q = serde_json::to_string(&pr.repository.name)?;

    for chunk in files.chunks(25) {
        let mut fields = String::new();
        for (i, (_, old_path, new_path, status)) in chunk.iter().enumerate() {
            if status != "added" && !base_ref.is_empty() {
                let p = if !old_path.is_empty() {
                    old_path
                } else {
                    new_path
                };
                if !p.is_empty() {
                    let expr = serde_json::to_string(&format!("{base_ref}:{p}"))?;
                    fields.push_str(&format!(
                        " b{i}: object(expression: {expr}) {{ ... on Blob {{ byteSize }} }}"
                    ));
                }
            }
            if status != "deleted" && !head_ref.is_empty() {
                let p = if !new_path.is_empty() {
                    new_path
                } else {
                    old_path
                };
                if !p.is_empty() {
                    let expr = serde_json::to_string(&format!("{head_ref}:{p}"))?;
                    fields.push_str(&format!(
                        " h{i}: object(expression: {expr}) {{ ... on Blob {{ byteSize }} }}"
                    ));
                }
            }
        }
        if fields.is_empty() {
            continue;
        }
        let q = format!("query {{ repository(owner: {owner_q}, name: {repo_q}) {{ {fields} }} }}");
        let raw = graphql_post(&q)?;
        graphql_errors(&raw)?;
        let val: serde_json::Value = serde_json::from_slice(&raw)?;
        let Some(repo_obj) = val.pointer("/data/repository").and_then(|v| v.as_object()) else {
            continue;
        };
        for (i, (key_path, _, _, _)) in chunk.iter().enumerate() {
            let before = repo_obj
                .get(&format!("b{i}"))
                .and_then(|v| v.get("byteSize"))
                .and_then(|v| v.as_u64());
            let after = repo_obj
                .get(&format!("h{i}"))
                .and_then(|v| v.get("byteSize"))
                .and_then(|v| v.as_u64());
            if before.is_some() || after.is_some() {
                out.insert(key_path.clone(), FileByteSizes { before, after });
            }
        }
    }
    Ok(out)
}

pub fn submit_review(action: &str, pr: &PR, body: &str) -> Result<()> {
    let event = match action {
        "approve" => "APPROVE",
        "request-changes" => "REQUEST_CHANGES",
        "comment" => "COMMENT",
        _ => bail!("unknown review action: {action}"),
    };
    let payload = if body.is_empty() {
        json!({ "event": event })
    } else {
        json!({ "event": event, "body": body })
    };
    github_rest(
        "POST",
        &format!("{}/pulls/{}/reviews", repo_path(pr), pr.number),
        Some(&payload),
    )?;
    Ok(())
}

/// Posts a reply on a review thread. The flag is set when GitHub holds it in a pending review.
pub fn reply_to_thread(thread_id: &str, body: &str) -> Result<(Comment, bool)> {
    let id = serde_json::to_string(thread_id)?;
    let body = serde_json::to_string(body)?;
    let out = graphql_post(&format!(
        "mutation {{ addPullRequestReviewThreadReply(input: {{pullRequestReviewThreadId: {id}, body: {body}}}) {{ comment {{ state author {{ login }} body bodyHTML createdAt diffHunk }} }} }}"
    ))?;
    graphql_errors(&out)?;
    let val: serde_json::Value = decode_json(&out)?;
    let comment = val
        .pointer("/data/addPullRequestReviewThreadReply/comment")
        .filter(|c| !c.is_null())
        .context("GitHub did not return the reply")?;
    let pending = comment["state"] == "PENDING";
    Ok((Comment::deserialize(comment)?, pending))
}

pub fn set_thread_resolved(thread_id: &str, resolved: bool) -> Result<()> {
    let id = serde_json::to_string(thread_id)?;
    let mutation = if resolved {
        "resolveReviewThread"
    } else {
        "unresolveReviewThread"
    };
    let out = graphql_post(&format!(
        "mutation {{ {mutation}(input: {{threadId: {id}}}) {{ thread {{ isResolved }} }} }}"
    ))?;
    graphql_errors(&out)
}

fn approve_run_path(pr: &PR, run_id: i64) -> String {
    format!("{}/actions/runs/{run_id}/approve", repo_path(pr))
}

/// Approves every held workflow run, trying them all even if one fails.
pub fn approve_workflow_runs(pr: &PR, run_ids: &[i64]) -> Result<()> {
    approve_runs_with(run_ids, |id| {
        github_rest("POST", &approve_run_path(pr, id), None).map(|_| ())
    })
}

fn approve_runs_with(run_ids: &[i64], approve: impl Fn(i64) -> Result<()>) -> Result<()> {
    let errs: Vec<String> = run_ids
        .iter()
        .filter_map(|&id| approve(id).err())
        .map(|e| e.to_string())
        .collect();
    let Some(first) = errs.first() else {
        return Ok(());
    };
    // GitHub answers a bare 404 both for a missing run and for a token without access.
    let reason = if first == "Not Found" {
        "workflow run not found, or no access to approve it"
    } else {
        first
    };
    if errs.len() == run_ids.len() {
        bail!("{reason}");
    }
    bail!(
        "approved {} of {} workflows: {reason}",
        run_ids.len() - errs.len(),
        run_ids.len()
    );
}

pub fn close_pr(pr: &PR) -> Result<()> {
    let payload = json!({ "state": "closed" });
    github_rest(
        "PATCH",
        &format!("{}/pulls/{}", repo_path(pr), pr.number),
        Some(&payload),
    )?;
    Ok(())
}

pub fn set_draft(pr: &PR, draft: bool) -> Result<()> {
    let owner = serde_json::to_string(&pr.repository.owner.login)?;
    let name = serde_json::to_string(&pr.repository.name)?;
    let out = graphql_post(&format!(
        "query {{ repository(owner: {owner}, name: {name}) {{ pullRequest(number: {}) {{ id }} }} }}",
        pr.number
    ))?;
    graphql_errors(&out)?;
    #[derive(Deserialize)]
    struct PrId {
        id: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Repo {
        pull_request: PrId,
    }
    #[derive(Deserialize)]
    struct Data {
        repository: Repo,
    }
    #[derive(Deserialize)]
    struct Resp {
        data: Data,
    }
    let resp: Resp = decode_json(&out)?;
    let id_json = serde_json::to_string(&resp.data.repository.pull_request.id)?;
    let mutation = if draft {
        "convertPullRequestToDraft"
    } else {
        "markPullRequestReadyForReview"
    };
    let out2 = graphql_post(&format!(
        "mutation {{ {mutation}(input: {{pullRequestId: {id_json}}}) {{ clientMutationId }} }}"
    ))?;
    graphql_errors(&out2)?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeOutcome {
    pub delete_ref: Option<String>,
    pub queued: bool,
}

pub fn merge_pr(
    pr: &PR,
    detail: &PrDetail,
    method_id: &str,
    delete_branch: bool,
    auto: bool,
    admin: bool,
) -> Result<MergeOutcome> {
    if auto {
        let id_json = serde_json::to_string(&detail.id)?;
        let out = graphql_post(&format!(
            "mutation {{ enablePullRequestAutoMerge(input: {{pullRequestId: {id_json}, mergeMethod: {method_id}}}) {{ clientMutationId }} }}"
        ))?;
        graphql_errors(&out)?;
        return Ok(MergeOutcome {
            delete_ref: None,
            queued: false,
        });
    }

    let payload = json!({
        "merge_method": method_id.to_lowercase(),
        "sha": detail.head_ref_oid,
    });
    let res = github_rest(
        "PUT",
        &format!("{}/pulls/{}/merge", repo_path(pr), pr.number),
        Some(&payload),
    );
    if let Err(err) = res {
        let lower = err.to_string().to_lowercase();
        if lower.contains("asynchronous merge") {
            let queued = merge_async(pr, &detail.head_ref_oid, method_id, admin)?;
            if queued {
                return Ok(MergeOutcome {
                    delete_ref: None,
                    queued: true,
                });
            }
        } else if lower.contains("merge queue") {
            gh_merge(pr, detail, method_id, delete_branch, admin)?;
            return Ok(MergeOutcome {
                delete_ref: None,
                queued: !admin,
            });
        } else {
            return Err(err);
        }
    }

    let delete_ref = if delete_branch && !detail.is_cross_repo && !detail.head_ref_name.is_empty() {
        Some(detail.head_ref_name.clone())
    } else {
        None
    };
    Ok(MergeOutcome {
        delete_ref,
        queued: false,
    })
}

fn merge_async(pr: &PR, sha: &str, method_id: &str, admin: bool) -> Result<bool> {
    let path = format!("{}/pulls/{}/merge-async", repo_path(pr), pr.number);
    let mut req = json!({
        "merge_method": method_id.to_lowercase(),
        "sha": sha,
        "bypass_rules": admin,
    });
    if admin {
        req["merge_action"] = json!("direct_merge");
    }

    #[derive(Deserialize)]
    struct Details {
        #[serde(default)]
        uuid: String,
        #[serde(default)]
        message: String,
    }
    #[derive(Deserialize)]
    struct Resp {
        #[serde(default)]
        status: String,
        #[serde(default)]
        details: Option<Details>,
    }

    let mut out = github_rest("PUT", &path, Some(&req))?;
    for i in 0..=120 {
        let r: Resp = serde_json::from_slice(&out)?;
        match r.status.as_str() {
            "merged" => return Ok(false),
            "enqueued" => return Ok(true),
            "failed" => {
                let msg = r
                    .details
                    .map(|d| d.message)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "merge failed".to_string());
                bail!("{msg}");
            }
            _ => {}
        }
        let uuid = r.details.map(|d| d.uuid).unwrap_or_default();
        if i >= 120 || uuid.is_empty() {
            bail!("merge still pending on GitHub");
        }
        std::thread::sleep(Duration::from_secs(1));
        out = github_rest("GET", &format!("{path}/{uuid}"), None)?;
    }
    bail!("merge still pending on GitHub")
}

fn gh_merge(
    pr: &PR,
    detail: &PrDetail,
    method_id: &str,
    delete_branch: bool,
    admin: bool,
) -> Result<()> {
    let flag = match method_id {
        "SQUASH" => "--squash",
        "MERGE" => "--merge",
        "REBASE" => "--rebase",
        _ => "--squash",
    };
    let mut args = vec![
        "pr".to_string(),
        "merge".to_string(),
        pr.number.to_string(),
        "--repo".to_string(),
        pr.slug(),
        flag.to_string(),
        "--match-head-commit".to_string(),
        detail.head_ref_oid.clone(),
    ];
    if delete_branch {
        args.push("--delete-branch".to_string());
    }
    if admin {
        args.push("--admin".to_string());
    }
    let out = Command::new("gh").args(&args).output()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !stderr.is_empty() {
            bail!("{stderr}");
        }
        bail!("gh pr merge exited with {}", out.status);
    }
    Ok(())
}

pub fn delete_branch(pr: &PR, branch: &str) -> Result<()> {
    let encoded: String = branch
        .split('/')
        .map(urlencoding)
        .collect::<Vec<_>>()
        .join("/");
    let res = github_rest(
        "DELETE",
        &format!("{}/git/refs/heads/{encoded}", repo_path(pr)),
        None,
    );
    if let Err(err) = res {
        if err.to_string().contains("Reference does not exist") {
            return Ok(());
        }
        bail!(
            "merged #{}, but deleting the branch failed: {err}",
            pr.number
        );
    }
    Ok(())
}

fn urlencoding(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewerCandidate {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub team: bool,
    #[serde(skip)]
    pub suggested: bool,
}

pub fn fetch_reviewer_candidates(pr: &PR) -> Result<Vec<ReviewerCandidate>> {
    let owner = pr.repository.owner.login.clone();
    let repo = pr.repository.name.clone();
    let number = pr.number;
    let owner_q = serde_json::to_string(&owner)?;
    let repo_q = serde_json::to_string(&repo)?;

    let q_users = format!(
        r#"{{ repository(owner: {owner_q}, name: {repo_q}) {{
            assignableUsers(first: 100) {{ nodes {{ login name }} }}
            pullRequest(number: {number}) {{ suggestedReviewers {{ reviewer {{ login name }} }} }}
        }} }}"#
    );
    let q_org = format!(
        r#"{{ organization(login: {owner_q}) {{
            teams(first: 100) {{ nodes {{ slug name }} }}
            membersWithRole(first: 100) {{ nodes {{ login name }} }}
        }} }}"#
    );

    let (users_out, org_out) = std::thread::scope(|s| {
        let h1 = s.spawn(|| graphql_post(&q_users));
        let h2 = s.spawn(|| graphql_post(&q_org));
        (h1.join().unwrap(), h2.join().unwrap())
    });

    let users_bytes = users_out?;
    #[derive(Deserialize, Default)]
    struct Person {
        #[serde(default, deserialize_with = "null_as_default")]
        login: String,
        #[serde(default, deserialize_with = "null_as_default")]
        name: String,
    }
    #[derive(Deserialize, Default)]
    struct Suggested {
        #[serde(default)]
        reviewer: Option<Person>,
    }
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase")]
    struct PrWrap {
        #[serde(default, deserialize_with = "null_as_default")]
        suggested_reviewers: Vec<Suggested>,
    }
    #[derive(Deserialize, Default)]
    struct PersonNodes {
        #[serde(default, deserialize_with = "null_as_default")]
        nodes: Vec<Person>,
    }
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase")]
    struct RepoData {
        #[serde(default)]
        assignable_users: PersonNodes,
        #[serde(default)]
        pull_request: Option<PrWrap>,
    }
    #[derive(Deserialize, Default)]
    struct UsersData {
        #[serde(default)]
        repository: Option<RepoData>,
    }
    #[derive(Deserialize, Default)]
    struct UsersResp {
        #[serde(default)]
        data: UsersData,
    }

    let uresp: UsersResp = serde_json::from_slice(&users_bytes)?;
    let mut cands = Vec::new();
    let mut seen = HashSet::new();

    if let Some(repo_data) = uresp.data.repository {
        if let Some(pr_wrap) = repo_data.pull_request {
            for s in pr_wrap.suggested_reviewers {
                if let Some(r) = s.reviewer
                    && !r.login.is_empty()
                    && seen.insert(r.login.clone())
                {
                    cands.push(ReviewerCandidate {
                        id: r.login,
                        name: r.name,
                        team: false,
                        suggested: true,
                    });
                }
            }
        }
        for u in repo_data.assignable_users.nodes {
            if !u.login.is_empty() && seen.insert(u.login.clone()) {
                cands.push(ReviewerCandidate {
                    id: u.login,
                    name: u.name,
                    team: false,
                    suggested: false,
                });
            }
        }
    }

    if let Ok(org_bytes) = org_out {
        #[derive(Deserialize, Default)]
        struct Team {
            #[serde(default, deserialize_with = "null_as_default")]
            slug: String,
            #[serde(default, deserialize_with = "null_as_default")]
            name: String,
        }
        #[derive(Deserialize, Default)]
        struct TeamNodes {
            #[serde(default, deserialize_with = "null_as_default")]
            nodes: Vec<Team>,
        }
        #[derive(Deserialize, Default)]
        #[serde(rename_all = "camelCase")]
        struct OrgData {
            #[serde(default)]
            teams: TeamNodes,
            #[serde(default)]
            members_with_role: PersonNodes,
        }
        #[derive(Deserialize, Default)]
        struct OrgWrap {
            #[serde(default)]
            organization: Option<OrgData>,
        }
        #[derive(Deserialize, Default)]
        struct OrgResp {
            #[serde(default)]
            data: OrgWrap,
        }
        if let Ok(oresp) = serde_json::from_slice::<OrgResp>(&org_bytes)
            && let Some(org) = oresp.data.organization
        {
            for u in org.members_with_role.nodes {
                if !u.login.is_empty() && seen.insert(u.login.clone()) {
                    cands.push(ReviewerCandidate {
                        id: u.login,
                        name: u.name,
                        team: false,
                        suggested: false,
                    });
                }
            }
            for t in org.teams.nodes {
                if !t.slug.is_empty() {
                    let id = format!("{owner}/{}", t.slug);
                    if seen.insert(id.clone()) {
                        cands.push(ReviewerCandidate {
                            id,
                            name: t.name,
                            team: true,
                            suggested: false,
                        });
                    }
                }
            }
        }
    }

    Ok(cands)
}

pub fn save_reviewers(pr: &PR, add: &[String], remove: &[String]) -> Result<()> {
    let path = format!("{}/pulls/{}/requested_reviewers", repo_path(pr), pr.number);
    let body_for = |ids: &[String]| {
        let mut reviewers = Vec::new();
        let mut team_reviewers = Vec::new();
        for id in ids {
            if let Some((_, slug)) = id.split_once('/') {
                team_reviewers.push(slug.to_string());
            } else {
                reviewers.push(id.clone());
            }
        }
        json!({ "reviewers": reviewers, "team_reviewers": team_reviewers })
    };
    if !add.is_empty() {
        github_rest("POST", &path, Some(&body_for(add)))?;
    }
    if !remove.is_empty() {
        github_rest("DELETE", &path, Some(&body_for(remove)))?;
    }
    Ok(())
}

/// A label a repository defines.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepoLabel {
    #[serde(default, deserialize_with = "null_as_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub color: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub description: String,
}

/// Every label the PR's repository defines.
pub fn fetch_repo_labels(pr: &PR) -> Result<Vec<RepoLabel>> {
    let mut all = Vec::new();
    for page in 1.. {
        let path = format!("{}/labels?per_page=100&page={page}", repo_path(pr));
        let got: Vec<RepoLabel> = serde_json::from_slice(&github_rest("GET", &path, None)?)?;
        let last = got.len() < 100;
        all.extend(got);
        if last {
            break;
        }
    }
    Ok(all)
}

pub fn save_labels(pr: &PR, add: &[String], remove: &[String]) -> Result<()> {
    // GitHub keeps PR labels on the issue of the same number.
    let path = format!("{}/issues/{}/labels", repo_path(pr), pr.number);
    if !add.is_empty() {
        github_rest("POST", &path, Some(&json!({ "labels": add })))?;
    }
    for name in remove {
        let res = github_rest("DELETE", &format!("{path}/{}", urlencoding(name)), None);
        if let Err(err) = res
            && !err.to_string().contains("Label does not exist")
        {
            return Err(err);
        }
    }
    Ok(())
}

pub fn percent_encode_component(s: &str, preserve_slashes: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let safe = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~')
            || (preserve_slashes && b == b'/');
        if safe {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

/// Builds a GitHub REST Contents API URL for fetching raw file bytes at a given commit/branch ref.
/// Works for both public and private repositories when requested with `Accept: application/vnd.github.raw+json`.
pub fn raw_repo_file_url(owner: &str, repo: &str, git_ref: &str, path: &str) -> String {
    let enc_owner = percent_encode_component(owner, false);
    let enc_repo = percent_encode_component(repo, false);
    let enc_path = percent_encode_component(path.trim_start_matches('/'), true);
    let enc_ref = percent_encode_component(git_ref, false);
    format!("https://api.github.com/repos/{enc_owner}/{enc_repo}/contents/{enc_path}?ref={enc_ref}")
}

pub fn is_github_contents_api_url(url: &str) -> bool {
    url.starts_with("https://api.github.com/repos/") && url.contains("/contents/")
}

/// Downloads an image, attaching the GitHub token only for GitHub hosts (signed URLs carry their own auth).
pub fn download_image(raw_url: &str) -> Result<Vec<u8>> {
    let url = raw_file_url(raw_url);
    if !url.starts_with("https://") && !url.starts_with("http://") {
        bail!("bad image url");
    }
    let fetch_once = |token: Option<&str>| -> Result<(u16, Vec<u8>)> {
        let mut req = agent().get(&url);
        if is_github_contents_api_url(&url) {
            req = req
                .set("Accept", "application/vnd.github.raw+json")
                .set("X-GitHub-Api-Version", "2022-11-28");
        }
        if let Some(tok) = token {
            req = req.set("Authorization", &format!("Bearer {tok}"));
        }
        match req.call() {
            Ok(resp) => {
                const MAX_IMAGE_BYTES: usize = 15 * 1024 * 1024;
                let status = resp.status();
                let mut bytes = Vec::new();
                use std::io::Read;
                resp.into_reader()
                    .take((MAX_IMAGE_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)?;
                if bytes.len() > MAX_IMAGE_BYTES {
                    bail!("image exceeds 15 MB limit");
                }
                Ok((status, bytes))
            }
            Err(ureq::Error::Status(code, _)) => Ok((code, Vec::new())),
            Err(e) => Err(anyhow!("image download failed: {e}")),
        }
    };

    let gh_host = is_github_host(&url);
    let token = if gh_host { load_gh_token().ok() } else { None };
    let (mut status, mut bytes) = fetch_once(token.as_deref())?;
    if status == 401
        && let Some(bad) = &token
    {
        invalidate_gh_token(bad);
        if let Ok(fresh) = refresh_gh_token() {
            let res = fetch_once(Some(&fresh))?;
            status = res.0;
            bytes = res.1;
        }
    }
    if !(200..300).contains(&status) {
        bail!("HTTP {status}");
    }
    Ok(bytes)
}

fn is_github_host(url: &str) -> bool {
    // Strictly require HTTPS before attaching a GitHub Bearer token.
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or("");
    matches!(
        host,
        "github.com" | "api.github.com" | "raw.githubusercontent.com"
    )
}

/// Maps `https://github.com/owner/repo/blob/...` or `/raw/...` to `raw.githubusercontent.com`.
pub fn raw_file_url(raw: &str) -> String {
    let Some(rest) = raw.strip_prefix("https://github.com/") else {
        return raw.to_string();
    };
    let parts: Vec<&str> = rest.splitn(4, '/').collect();
    if parts.len() == 4 && (parts[2] == "blob" || parts[2] == "raw") {
        return format!(
            "https://raw.githubusercontent.com/{}/{}/{}",
            parts[0], parts[1], parts[3]
        );
    }
    raw.to_string()
}

const DEFAULT_DEV_DIRS: [&str; 9] = [
    "Development",
    "dev",
    "projects",
    "code",
    "src",
    "repos",
    "github",
    "git",
    "",
];

/// Searches common dev directories for a local clone of `owner/name`, verifying its origin remote.
pub fn find_repo_path(owner: &str, name: &str) -> Option<PathBuf> {
    let var = |key| std::env::var(key).unwrap_or_default();
    find_repo_in(Path::new(&var("HOME")), &var("SUP_DEV_DIR"), owner, name)
}

fn find_repo_in(home: &Path, dev_dir: &str, owner: &str, name: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if !dev_dir.is_empty() {
        candidates.push(PathBuf::from(dev_dir).join(name));
    }
    for d in DEFAULT_DEV_DIRS {
        if d.is_empty() {
            candidates.push(home.join(name));
        } else {
            candidates.push(home.join(d).join(name));
        }
    }
    let want = format!("{owner}/{name}");
    for path in candidates {
        if !path.join(".git").exists() {
            continue;
        }
        let Ok(out) = Command::new("git")
            .args(["-C", &path.to_string_lossy(), "remote", "get-url", "origin"])
            .output()
        else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        let remote = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if let Ok(slug) = slug_from_remote(&remote)
            && slug.eq_ignore_ascii_case(&want)
        {
            return Some(path);
        }
    }
    None
}

/// Returns the worktree path if `branch` is already checked out in a worktree.
pub fn find_worktree_path(repo_path: &PathBuf, branch: &str) -> Option<PathBuf> {
    let out = Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .current_dir(repo_path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let target = format!("branch refs/heads/{branch}");
    let mut current = String::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            current = p.to_string();
        } else if line == target && !current.is_empty() {
            return Some(PathBuf::from(current));
        }
    }
    None
}

/// Checks out `pr` locally via `gh pr checkout` if installed, otherwise plain `git fetch` + `git checkout`.
pub fn checkout_pr(pr: &PR) -> Result<PathBuf> {
    let slug = pr.slug();
    let Some(repo_path) = find_repo_path(&pr.repository.owner.login, &pr.repository.name) else {
        bail!("No clone of {slug} found (clone {slug} or set SUP_DEV_DIR)");
    };
    if let Some(wt) = find_worktree_path(&repo_path, &pr.head_ref_name) {
        return Ok(wt);
    }
    match Command::new("gh")
        .args(["pr", "checkout", &pr.number.to_string(), "--repo", &slug])
        .current_dir(&repo_path)
        .output()
    {
        Ok(out) if out.status.success() => Ok(repo_path),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            bail!(
                "gh pr checkout failed: {}",
                if stderr.is_empty() {
                    out.status.to_string()
                } else {
                    stderr
                }
            );
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            git_checkout_pr(&repo_path, pr.number, &pr.head_ref_name)?;
            Ok(repo_path)
        }
        Err(e) => Err(e.into()),
    }
}

/// Checks out a PR with git alone, for when the GitHub CLI isn't installed.
/// An existing branch only moves forward, so its own commits are never dropped.
fn git_checkout_pr(repo: &Path, number: i64, head: &str) -> Result<()> {
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .context("failed to run git")
    };
    let error = |out: &std::process::Output| {
        let text = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if text.is_empty() {
            out.status.to_string()
        } else {
            text
        }
    };
    // A fork's PR often comes from its main; that isn't this clone's main.
    let branch = match head {
        "" | "main" | "master" => format!("pr-{number}"),
        h if h.starts_with('-') => format!("pr-{number}"),
        h => h.to_string(),
    };
    let fetch = git(&["fetch", "origin", &format!("refs/pull/{number}/head")])?;
    if !fetch.status.success() {
        bail!("git fetch failed: {}", error(&fetch));
    }
    let local = format!("refs/heads/{branch}");
    if git(&["show-ref", "--verify", "--quiet", &local])?
        .status
        .success()
        && !git(&["merge-base", "--is-ancestor", &local, "FETCH_HEAD"])?
            .status
            .success()
    {
        bail!("your branch {branch} has commits that aren't in the PR, so it was left alone");
    }
    // Safe to reset: everything on the branch is in the PR.
    let co = git(&["checkout", "-B", &branch, "FETCH_HEAD", "--"])?;
    if !co.status.success() {
        bail!("git checkout failed: {}", error(&co));
    }
    Ok(())
}

/// Runs git without the repo's hooks: with a relative `core.hooksPath`, a PR could bring its own.
fn git_no_hooks(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(["-c", "core.hooksPath=/dev/null"])
        // Give up on a stalled connection.
        .args(["-c", "http.lowSpeedLimit=1", "-c", "http.lowSpeedTime=20"])
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .context("failed to run git")?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!("git {} failed: {text}", args[0]);
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The PR's own worktree, and whether it was left behind the PR because someone is using it.
pub fn pr_worktree(pr: &PR) -> Result<(PathBuf, bool)> {
    let slug = pr.slug();
    let Some(repo) = find_repo_path(&pr.repository.owner.login, &pr.repository.name) else {
        bail!("No clone of {slug} found (clone {slug} or set SUP_DEV_DIR)");
    };
    let dir = pr_worktree_dir(pr)?;
    let behind = pr_worktree_at(&repo, &dir, pr.number)?;
    Ok((dir, behind))
}

fn pr_worktree_dir(pr: &PR) -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME isn't set")?;
    Ok(Path::new(&home)
        .join(".sup/worktrees")
        .join(format!("{}-{}", pr.slug(), pr.number)))
}

/// Changes nothing, since an agent may be working in the worktree.
pub fn pr_worktree_behind(pr: &PR) -> bool {
    pr_worktree_dir(pr).is_ok_and(|dir| is_behind(&dir, pr.number).unwrap_or(false))
}

fn is_behind(dir: &Path, number: i64) -> Result<bool> {
    let pull = format!("refs/pull/{number}/head");
    let latest = git_no_hooks(dir, &["ls-remote", "origin", &pull])?;
    let head = git_no_hooks(dir, &["rev-parse", "HEAD"])?;
    Ok(!latest.is_empty() && !latest.starts_with(&head))
}

/// Whether a program, such as an agent, is running in `dir`.
fn in_use(dir: &Path) -> bool {
    Command::new("lsof")
        .args(["-t", "-a", "-d", "cwd", "--"])
        .arg(dir)
        .output()
        .map_or(true, |out| !out.stdout.is_empty())
}

fn pr_worktree_at(repo: &Path, dir: &Path, number: i64) -> Result<bool> {
    // A ref of its own: any other fetch in the clone rewrites FETCH_HEAD.
    let fetched = format!("refs/sup/fetch-{number}");
    let pull = format!("+refs/pull/{number}/head:{fetched}");
    // The commit Sup last checked out, to tell its own checkout from someone's work.
    let mark = format!("refs/sup/pr-{number}");
    let fetch = |at: &Path| {
        git_no_hooks(at, &["fetch", "origin", &pull])?;
        git_no_hooks(at, &["rev-parse", &fetched])
    };
    if !dir.join(".git").exists() {
        let latest = fetch(repo)?;
        git_no_hooks(repo, &["update-ref", &mark, &latest])?;
        // --force: the folder may have been deleted without telling git.
        let path = dir.to_string_lossy();
        let add = ["worktree", "add", "--force", "--detach", &path, &latest];
        git_no_hooks(repo, &add)?;
        return Ok(false);
    }
    if git_no_hooks(dir, &["rev-parse", "--git-dir"]).is_err() {
        bail!(
            "{} belongs to a clone that was moved or deleted. Remove that folder and try again",
            dir.display()
        );
    }
    let latest = fetch(dir)?;
    let head = git_no_hooks(dir, &["rev-parse", "HEAD"])?;
    if head == latest {
        git_no_hooks(dir, &["update-ref", &mark, &latest])?;
        return Ok(false);
    }
    let untouched = !in_use(dir)
        && git_no_hooks(dir, &["rev-parse", &mark]).is_ok_and(|m| m == head)
        && git_no_hooks(dir, &["status", "--porcelain"])?.is_empty();
    if untouched {
        git_no_hooks(dir, &["checkout", "--detach", &latest])?;
        git_no_hooks(dir, &["update-ref", &mark, &latest])?;
    }
    Ok(!untouched)
}

/// Writes checkout path to `SUP_SELECTION_FILE` (without following symlinks) if configured.
pub fn write_selection_if_env(dir: &Path) {
    let Ok(path) = std::env::var("SUP_SELECTION_FILE") else {
        return;
    };
    if path.is_empty() {
        return;
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(target_os = "macos")]
        const O_NOFOLLOW: i32 = 0x0100;
        #[cfg(not(target_os = "macos"))]
        const O_NOFOLLOW: i32 = 0x20000;
        if let Ok(mut f) = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags(O_NOFOLLOW)
            .mode(0o600)
            .open(&path)
        {
            let _ = f.write_all(dir.to_string_lossy().as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkout_without_gh_never_drops_local_commits() {
        let dir = tempfile::tempdir().unwrap();
        let (origin, clone) = (dir.path().join("origin"), dir.path().join("clone"));
        let git = |at: &Path, args: &[&str]| {
            let out = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(args)
                .current_dir(at)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        let commit = |at: &Path, msg: &str| {
            git(at, &["commit", "-q", "--allow-empty", "-m", msg]);
            git(at, &["rev-parse", "HEAD"])
        };
        fs::create_dir(&origin).unwrap();
        git(&origin, &["init", "-q", "-b", "main"]);
        let base = commit(&origin, "base");
        git(dir.path(), &["clone", "-q", "origin", "clone"]);
        let pr1 = commit(&origin, "pr 1");
        git(&origin, &["update-ref", "refs/pull/7/head", &pr1]);
        let at = |r: &str| git(&clone, &["rev-parse", r]);

        // A new branch, then one that's behind the PR.
        git_checkout_pr(&clone, 7, "fix").unwrap();
        assert_eq!((at("fix"), at("HEAD")), (pr1.clone(), pr1));
        git(&clone, &["checkout", "-q", "main"]);
        let pr2 = commit(&origin, "pr 2");
        git(&origin, &["update-ref", "refs/pull/7/head", &pr2]);
        git_checkout_pr(&clone, 7, "fix").unwrap();
        assert_eq!(at("fix"), pr2);

        // One with a commit of its own is left alone.
        let mine = commit(&clone, "unpushed");
        git(&clone, &["checkout", "-q", "main"]);
        let err = git_checkout_pr(&clone, 7, "fix").unwrap_err().to_string();
        assert!(err.contains("commits that aren't in the PR"), "{err}");
        assert_eq!((at("fix"), at("HEAD")), (mine, base.clone()));

        // A PR from a fork's main doesn't move ours.
        git_checkout_pr(&clone, 7, "main").unwrap();
        assert_eq!((at("main"), at("pr-7")), (base, pr2.clone()));

        // It gets its own worktree and leaves the clone's checkout alone, hooks included.
        let (before, wt) = (at("HEAD"), dir.path().join("wt/o/r-7"));
        fs::create_dir(origin.join("hooks")).unwrap();
        let hook = origin.join("hooks/post-checkout");
        fs::write(&hook, "#!/bin/sh\ntouch hook-ran\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        }
        git(&origin, &["add", "hooks"]);
        let pr3 = commit(&origin, "pr 3");
        git(&origin, &["update-ref", "refs/pull/7/head", &pr3]);
        git(&clone, &["config", "core.hooksPath", "hooks"]);
        let wt_head = || git(&wt, &["rev-parse", "HEAD"]);
        assert!(!pr_worktree_at(&clone, &wt, 7).unwrap());
        assert_eq!((wt_head(), at("HEAD")), (pr3.clone(), before));
        assert!(!wt.join("hook-ran").exists());

        // It follows the PR, even after a force-push.
        git(&origin, &["update-ref", "refs/pull/7/head", &pr2]);
        assert!(!pr_worktree_at(&clone, &wt, 7).unwrap());
        assert_eq!(wt_head(), pr2);

        assert!(!is_behind(&wt, 7).unwrap());

        // Not under a running agent.
        git(&origin, &["update-ref", "refs/pull/7/head", &pr3]);
        let mut agent = Command::new("sleep")
            .arg("60")
            .current_dir(&wt)
            .spawn()
            .unwrap();
        assert!(pr_worktree_at(&clone, &wt, 7).unwrap());
        assert_eq!(wt_head(), pr2);
        agent.kill().unwrap();
        agent.wait().unwrap();

        // One brought up to date by hand still follows the PR.
        git(&wt, &["checkout", "--detach", &pr3]);
        assert!(!pr_worktree_at(&clone, &wt, 7).unwrap());
        git(&origin, &["update-ref", "refs/pull/7/head", &pr2]);
        assert!(!pr_worktree_at(&clone, &wt, 7).unwrap());
        assert_eq!(wt_head(), pr2);

        // Not over someone's changes.
        git(&origin, &["update-ref", "refs/pull/7/head", &pr3]);
        fs::write(wt.join("notes"), "mine").unwrap();
        assert!(pr_worktree_at(&clone, &wt, 7).unwrap());
        assert_eq!(wt_head(), pr2);
        assert!(is_behind(&wt, 7).unwrap());

        // A folder deleted by hand comes back.
        fs::remove_dir_all(&wt).unwrap();
        assert!(!pr_worktree_at(&clone, &wt, 7).unwrap());
        assert_eq!(wt_head(), pr3);

        // One whose clone is gone says what to do.
        fs::rename(&clone, dir.path().join("moved")).unwrap();
        let err = pr_worktree_at(&dir.path().join("moved"), &wt, 7).unwrap_err();
        assert!(err.to_string().contains("Remove that folder"), "{err}");
    }
    use std::cell::RefCell;
    use std::io::{BufRead, BufReader, Write};
    use std::sync::Arc;

    thread_local! {
        pub static API_ROOT: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    type Request = (String, serde_json::Value);

    /// A local GitHub for this thread: answers each "METHOD /path" with the
    /// given status and body (`200 {}` when unlisted) and records requests.
    fn fake_github(replies: &[(&str, u16, &str)]) -> Arc<Mutex<Vec<Request>>> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        API_ROOT.set(Some(root));
        *token_lock().lock().unwrap() = "test-token".into();
        let replies: Vec<(String, u16, String)> = replies
            .iter()
            .map(|(r, status, body)| (r.to_string(), *status, body.to_string()))
            .collect();
        let seen: Arc<Mutex<Vec<Request>>> = Arc::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut r = BufReader::new(stream);
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let route = line.rsplit_once(' ').unwrap().0.to_string();
                let mut len = 0;
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    if let Some(n) = h.to_lowercase().strip_prefix("content-length:") {
                        len = n.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                let json = serde_json::from_slice(&body).unwrap_or_default();
                log.lock().unwrap().push((route.clone(), json));
                let reply = replies.iter().find(|x| x.0 == route);
                let (status, text) = reply.map_or((200, "{}"), |x| (x.1, x.2.as_str()));
                let _ = write!(
                    r.get_mut(),
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
            }
        });
        seen
    }

    fn pr7() -> PR {
        serde_json::from_value(json!({
            "number": 7, "repository": {"name": "sup", "owner": {"login": "superultrainc"}},
        }))
        .unwrap()
    }

    fn detail(v: serde_json::Value) -> PrDetail {
        serde_json::from_value(v).unwrap()
    }

    const PULL: &str = "/repos/superultrainc/sup/pulls/7";
    const ISSUE: &str = "/repos/superultrainc/sup/issues/7";

    #[test]
    fn reviews_go_through_the_api() {
        let seen = fake_github(&[]);
        submit_review("request-changes", &pr7(), "please fix").unwrap();
        let want = json!({"event": "REQUEST_CHANGES", "body": "please fix"});
        assert_eq!(
            seen.lock().unwrap()[0],
            (format!("POST {PULL}/reviews"), want)
        );
    }

    #[test]
    fn labels_are_added_together_and_removed_one_by_one() {
        let gone = format!("DELETE {ISSUE}/labels/old");
        let seen = fake_github(&[(&gone, 404, r#"{"message":"Label does not exist"}"#)]);
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        save_labels(&pr7(), &s(&["bug", "ui"]), &s(&["old", "area: a/b"])).unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(
            seen[0],
            (
                format!("POST {ISSUE}/labels"),
                json!({"labels": ["bug", "ui"]})
            )
        );
        assert_eq!(seen[1].0, gone);
        assert_eq!(seen[2].0, format!("DELETE {ISSUE}/labels/area%3A%20a%2Fb"));
        assert_eq!(seen.len(), 3);
    }

    #[test]
    fn a_refused_label_change_is_an_error() {
        let del = format!("DELETE {ISSUE}/labels/bug");
        fake_github(&[(&del, 403, r#"{"message":"Must have triage rights"}"#)]);
        let err = save_labels(&pr7(), &[], &["bug".into()]).unwrap_err();
        assert!(err.to_string().contains("triage rights"), "{err}");
    }

    #[test]
    fn repo_labels_are_read_page_by_page() {
        let page = |n: usize| {
            let v: Vec<_> = (0..n)
                .map(|i| json!({"name": format!("l{i}"), "color": "ff0000", "description": null}))
                .collect();
            serde_json::to_string(&v).unwrap()
        };
        let route = |p: u32| format!("GET /repos/superultrainc/sup/labels?per_page=100&page={p}");
        let seen = fake_github(&[(&route(1), 200, &page(100)), (&route(2), 200, &page(3))]);
        let labels = fetch_repo_labels(&pr7()).unwrap();
        assert_eq!((labels.len(), seen.lock().unwrap().len()), (103, 2));
        assert_eq!(
            (labels[0].color.as_str(), labels[0].description.as_str()),
            ("ff0000", "")
        );
    }

    #[test]
    fn replying_to_a_thread_returns_the_new_comment() {
        let reply = r#"{"data":{"addPullRequestReviewThreadReply":{"comment":
            {"state":"SUBMITTED","author":{"login":"max"},"body":"done","createdAt":"2026-12-01T10:00:00Z"}}}}"#;
        let seen = fake_github(&[("POST /graphql", 200, reply)]);
        let (c, pending) = reply_to_thread("PRRT_1", "say \"hi\"\nnow").unwrap();
        assert!(!pending);
        assert_eq!(
            (c.body.as_str(), c.author.unwrap().login.as_str()),
            ("done", "max")
        );
        let query = seen.lock().unwrap()[0].1["query"]
            .as_str()
            .unwrap()
            .to_string();
        for part in [
            "addPullRequestReviewThreadReply",
            "comment { state ",
            r#"pullRequestReviewThreadId: "PRRT_1""#,
            r#"body: "say \"hi\"\nnow""#,
        ] {
            assert!(query.contains(part), "{query}");
        }
    }

    #[test]
    fn a_reply_held_in_a_pending_review_says_so() {
        let reply = r#"{"data":{"addPullRequestReviewThreadReply":{"comment":
            {"state":"PENDING","body":"later"}}}}"#;
        fake_github(&[("POST /graphql", 200, reply)]);
        assert!(reply_to_thread("PRRT_1", "later").unwrap().1);
    }

    #[test]
    fn resolving_and_unresolving_use_their_mutations() {
        let seen = fake_github(&[]);
        set_thread_resolved("PRRT_1", true).unwrap();
        set_thread_resolved("PRRT_1", false).unwrap();
        let seen = seen.lock().unwrap();
        for (i, name) in ["{ resolveReviewThread", "{ unresolveReviewThread"]
            .iter()
            .enumerate()
        {
            assert_eq!(seen[i].0, "POST /graphql");
            let query = seen[i].1["query"].as_str().unwrap();
            assert!(
                query.contains(name) && query.contains("\"PRRT_1\""),
                "{query}"
            );
        }
    }

    #[test]
    fn a_refused_thread_mutation_says_why() {
        let reply = r#"{"data":null,"errors":[{"message":"Resource not accessible"}]}"#;
        fake_github(&[("POST /graphql", 200, reply)]);
        let err = set_thread_resolved("PRRT_1", true).unwrap_err();
        assert_eq!(err.to_string(), "Resource not accessible");
        let err = reply_to_thread("PRRT_1", "x").unwrap_err();
        assert_eq!(err.to_string(), "Resource not accessible");
    }

    #[test]
    fn threads_cached_without_an_id_still_load() {
        let d = detail(json!({"reviewThreads": {"nodes": [
            {"path": "a.rs", "isResolved": true, "comments": {"nodes": [{"body": "hm"}]}},
            {"id": null, "path": "b.rs"},
        ]}}));
        let threads = &d.review_threads.nodes;
        assert!(threads.iter().all(|t| t.id.is_empty()));
        assert!(threads[0].is_resolved);
        assert_eq!(threads[0].comments.nodes[0].body, "hm");
    }

    #[test]
    fn reviewer_changes_split_out_teams() {
        let seen = fake_github(&[]);
        let add = ["max".to_string(), "superultrainc/backend".to_string()];
        save_reviewers(&pr7(), &add, &["ben".to_string()]).unwrap();
        let path = format!("{PULL}/requested_reviewers");
        let seen = seen.lock().unwrap();
        assert_eq!(
            seen[0],
            (
                format!("POST {path}"),
                json!({"reviewers": ["max"], "team_reviewers": ["backend"]})
            )
        );
        assert_eq!(
            seen[1],
            (
                format!("DELETE {path}"),
                json!({"reviewers": ["ben"], "team_reviewers": []})
            )
        );
    }

    #[test]
    fn merging_pins_the_head_and_hands_back_the_branch() {
        let refs = "DELETE /repos/superultrainc/sup/git/refs/heads/feature/x";
        let seen = fake_github(&[(refs, 422, r#"{"message":"Reference does not exist"}"#)]);
        let mut d = detail(json!({"headRefOid": "abc123", "headRefName": "feature/x"}));
        let out = merge_pr(&pr7(), &d, "SQUASH", true, false, false).unwrap();
        assert_eq!(out.delete_ref.as_deref(), Some("feature/x"));
        // Already deleted is fine.
        delete_branch(&pr7(), "feature/x").unwrap();
        {
            let seen = seen.lock().unwrap();
            let want = json!({"merge_method": "squash", "sha": "abc123"});
            assert_eq!(seen[0], (format!("PUT {PULL}/merge"), want));
            assert_eq!(seen[1].0, refs);
        }
        // A fork's branch isn't ours to delete.
        d.is_cross_repo = true;
        let out = merge_pr(&pr7(), &d, "SQUASH", true, false, false).unwrap();
        assert_eq!(out.delete_ref, None);
    }

    #[test]
    fn auto_merge_uses_the_mutation() {
        let seen = fake_github(&[]);
        let d = detail(json!({"id": "PR_kwDO123", "headRefOid": "abc"}));
        merge_pr(&pr7(), &d, "SQUASH", false, true, false).unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].0, "POST /graphql");
        let query = seen[0].1["query"].as_str().unwrap();
        for part in ["enablePullRequestAutoMerge", "\"PR_kwDO123\"", "SQUASH"] {
            assert!(query.contains(part), "{query}");
        }
    }

    #[test]
    fn stacked_merges_fall_back_to_the_async_endpoint() {
        let merge = format!("PUT {PULL}/merge");
        let start = format!("PUT {PULL}/merge-async");
        let poll = format!("GET {PULL}/merge-async/u1");
        let refused = r#"{"message":"Use the asynchronous merge endpoint instead."}"#;
        let seen = fake_github(&[
            (&merge, 422, refused),
            (
                &start,
                200,
                r#"{"status":"pending","details":{"uuid":"u1"}}"#,
            ),
            (&poll, 200, r#"{"status":"merged","details":{}}"#),
        ]);
        let d = detail(json!({"headRefOid": "abc123", "headRefName": "feature/x"}));
        let out = merge_pr(&pr7(), &d, "SQUASH", true, false, false).unwrap();
        assert_eq!(out.delete_ref.as_deref(), Some("feature/x"));
        assert!(!out.queued);
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 3);
            assert_eq!(seen[1].1["merge_method"], "squash");
            assert_eq!(seen[1].1["sha"], "abc123");
        }

        let failed = r#"{"status":"failed","details":{"message":"Required checks failed"}}"#;
        fake_github(&[(&merge, 422, refused), (&start, 200, failed)]);
        let err = merge_pr(&pr7(), &d, "SQUASH", false, false, false).unwrap_err();
        assert_eq!(err.to_string(), "Required checks failed");
    }

    #[test]
    fn api_errors_say_what_github_said() {
        let path = format!("{PULL}/merge");
        let route = format!("PUT {path}");
        fake_github(&[(
            &route,
            422,
            r#"{"message":"Head branch was modified","errors":[{"message":"Review and try again"}]}"#,
        )]);
        let err = github_rest("PUT", &path, Some(&json!({}))).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Head branch was modified: Review and try again"
        );
    }

    #[test]
    fn a_search_error_is_not_an_empty_result() {
        let reply = r#"{"data":null,"errors":[{"message":"API rate limit exceeded"}]}"#;
        fake_github(&[("POST /graphql", 200, reply)]);
        let err = format!("{:#}", fetch_search_page("is:pr", "").err().unwrap());
        assert!(err.contains("rate limit"), "{err}");
    }

    #[test]
    fn repo_lookup_checks_the_origin() {
        let home = std::env::temp_dir().join(format!("sup-repo-lookup-{}", std::process::id()));
        let clone = |dir: &Path, origin: &str| {
            let git = |args: &[&str]| {
                let out = Command::new("git").args(args).output().unwrap();
                assert!(out.status.success(), "{out:?}");
            };
            let dir = dir.to_str().unwrap();
            git(&["init", "-q", dir]);
            git(&["-C", dir, "remote", "add", "origin", origin]);
        };
        let other = home.join("other");
        clone(&other.join("api"), "git@github.com:someone-else/api.git");
        let ours = home.join("Development").join("api");
        clone(&ours, "git@github.com-work:acme/api.git");
        let find = |owner| find_repo_in(&home, other.to_str().unwrap(), owner, "api");
        assert_eq!(find("acme"), Some(ours));
        assert_eq!(find("nobody"), None);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn strip_controls_drops_exactly_the_control_characters() {
        let chars = (0..0x180)
            .filter_map(char::from_u32)
            .chain(['é', '€', '🚀']);
        for c in chars {
            for pad in [0, 1, 15, 16, 17, 40] {
                let s = format!("{}{c}{c}tail{c}", "a".repeat(pad));
                let want: String = s.chars().filter(|&c| !is_control(c)).collect();
                assert_eq!(strip_controls(&s), want, "{c:?} {pad}");
            }
        }
    }

    #[test]
    fn test_strip_controls() {
        assert_eq!(
            strip_controls("hello\x1b[31mworld\n\t\r"),
            "hello[31mworld\n\t\r"
        );
        let j = br#"{"a":"ok\u001b[0m\n\t","b":"hi"}"#;
        let cleaned = strip_json_controls(j);
        assert_eq!(
            String::from_utf8(cleaned).unwrap(),
            r#"{"a":"ok[0m\n\t","b":"hi"}"#
        );
        let j = br#"{"a":"x\b\by\f","path":"C:\\b\\f","n":"\r\n\t"}"#;
        assert_eq!(
            String::from_utf8(strip_json_controls(j)).unwrap(),
            r#"{"a":"xy","path":"C:\\b\\f","n":"\r\n\t"}"#
        );
    }

    #[test]
    fn test_approve_run_path() {
        let mut pr = PR::default();
        pr.repository.owner.login = "acme".into();
        pr.repository.name = "web".into();
        assert_eq!(
            approve_run_path(&pr, 51107601153),
            "/repos/acme/web/actions/runs/51107601153/approve"
        );
    }

    #[test]
    fn test_approve_runs_tries_all_and_reports_failures() {
        let run = |fail: &[i64], msg: &str| {
            let seen = std::cell::RefCell::new(Vec::new());
            let res = approve_runs_with(&[1, 2, 3], |id| {
                seen.borrow_mut().push(id);
                if fail.contains(&id) {
                    Err(anyhow!("{msg}"))
                } else {
                    Ok(())
                }
            });
            assert_eq!(seen.into_inner(), vec![1, 2, 3]);
            res.map_err(|e| e.to_string())
        };
        assert_eq!(run(&[], ""), Ok(()));
        assert_eq!(
            run(&[1, 2, 3], "Must have admin rights to Repository."),
            Err("Must have admin rights to Repository.".into())
        );
        assert_eq!(
            run(&[1], "Not Found"),
            Err(
                "approved 2 of 3 workflows: workflow run not found, or no access to approve it"
                    .into()
            )
        );
    }

    #[test]
    fn test_raw_file_url() {
        assert_eq!(
            raw_file_url("https://github.com/acme/web/blob/main/img.png"),
            "https://raw.githubusercontent.com/acme/web/main/img.png"
        );
        assert_eq!(
            raw_file_url("https://user-images.githubusercontent.com/1/a.png"),
            "https://user-images.githubusercontent.com/1/a.png"
        );
    }

    #[test]
    fn test_is_github_host_requires_https() {
        assert!(is_github_host("https://api.github.com/repos/a/b"));
        assert!(is_github_host("https://raw.githubusercontent.com/a/b"));
        assert!(!is_github_host("http://api.github.com/repos/a/b"));
        assert!(!is_github_host("http://raw.githubusercontent.com/a/b"));
        assert!(!is_github_host("https://example.com/a.png"));
    }

    #[test]
    fn test_classify_gh_error() {
        assert_eq!(
            classify_gh_error("failed to run `gh auth token`"),
            Some(GhAuthProblem::CliMissing)
        );
        assert_eq!(
            classify_gh_error(
                "gh CLI not installed — install GitHub CLI (`brew install gh`) and run `gh auth login`"
            ),
            Some(GhAuthProblem::CliMissing)
        );
        assert_eq!(
            classify_gh_error("not signed in to GitHub CLI — run `gh auth login`"),
            Some(GhAuthProblem::NotAuthenticated)
        );
        assert_eq!(
            classify_gh_error("failed to read gh auth token (no token). Run: gh auth login"),
            Some(GhAuthProblem::NotAuthenticated)
        );
        assert_eq!(classify_gh_error("HTTP 502 Bad Gateway"), None);
    }

    #[test]
    fn test_parse_device_flow_responses() {
        let start = parse_device_start_json(
            br#"{"device_code":"dev123","user_code":"WXYZ-4829","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#,
        )
        .unwrap();
        assert_eq!(start.device_code, "dev123");
        assert_eq!(start.user_code, "WXYZ-4829");
        assert_eq!(start.interval, 5);

        assert_eq!(
            parse_device_poll_json(br#"{"error":"authorization_pending"}"#),
            DevicePollResult::Pending
        );
        assert_eq!(
            parse_device_poll_json(br#"{"error":"slow_down","interval":10}"#),
            DevicePollResult::SlowDown(10)
        );
        assert_eq!(
            parse_device_poll_json(br#"{"error":"expired_token"}"#),
            DevicePollResult::Expired
        );
        assert_eq!(
            parse_device_poll_json(br#"{"error":"access_denied"}"#),
            DevicePollResult::Denied
        );
        assert_eq!(
            parse_device_poll_json(br#"{"access_token":"gho_testtoken123"}"#),
            DevicePollResult::Authorized("gho_testtoken123".to_string())
        );
    }

    #[test]
    fn test_search_shards_include_personal_repos_and_external_authored_prs() {
        let orgs = vec!["acme".to_string(), "beta".to_string()];
        assert_eq!(
            search_shards(&orgs, false),
            vec![
                "org:acme is:pr is:open",
                "org:beta is:pr is:open",
                "user:@me is:pr is:open",
                "author:@me is:pr is:open -org:acme -org:beta -user:@me",
            ]
        );
        assert_eq!(
            search_shards(&orgs, true),
            vec!["involves:@me is:pr is:open"]
        );
    }
}

#[cfg(test)]
mod strip_tests {
    use super::{is_control, strip_controls, strip_json_controls};

    /// The byte-at-a-time walk the block scan replaced.
    fn walk(b: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(b.len());
        // `b[kept..i]` is clean and not yet copied, so long runs go out in one memcpy.
        let (mut kept, mut i) = (0, 0);
        while let Some(at) = memchr::memchr3(b'\\', 0x7f, 0xc2, &b[i..]) {
            i += at;
            let skip = match b[i] {
                b'\\' if i + 1 < b.len() => {
                    if matches!(b[i + 1], b'b' | b'f') {
                        2
                    } else if b[i + 1] == b'u'
                        && i + 6 <= b.len()
                        && let Ok(hex_str) = std::str::from_utf8(&b[i + 2..i + 6])
                        && let Ok(v) = u32::from_str_radix(hex_str, 16)
                        && let Some(ch) = char::from_u32(v)
                        && is_control(ch)
                    {
                        6
                    } else {
                        i += 2;
                        continue;
                    }
                }
                0x7f => 1,
                0xc2 if i + 1 < b.len() && (0x80..=0x9f).contains(&b[i + 1]) => 2,
                _ => {
                    i += 1;
                    continue;
                }
            };
            out.extend_from_slice(&b[kept..i]);
            i += skip;
            kept = i;
        }
        out.extend_from_slice(&b[kept..]);
        out
    }

    #[test]
    fn json_strip_matches_the_scalar_walk() {
        let atoms: [&[u8]; 17] = [
            b"a", b" ", b"\\", b"u", b"\"", b"n", b"0", b"1", b"b", b"f", b"00", b"\x7f", b"\xc2",
            b"\x80", b"\x9f", b"\xa0", b"\\u001",
        ];
        let mut seed = 1u64;
        for len in (0..300).cycle().take(40_000) {
            let mut s = Vec::new();
            for _ in 0..len {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                s.extend_from_slice(atoms[(seed >> 33) as usize % atoms.len()]);
            }
            assert_eq!(strip_json_controls(&s), walk(&s), "{s:?}");
        }
    }

    #[test]
    fn json_strip_drops_backspace_and_form_feed_escapes() {
        let j = br#"{"a":"x\b\by\f","path":"C:\\b\\f","n":"\r\n\t"}"#;
        let want = r#"{"a":"xy","path":"C:\\b\\f","n":"\r\n\t"}"#;
        assert_eq!(String::from_utf8(strip_json_controls(j)).unwrap(), want);
        // At every offset, so each block lane and the tail are covered.
        for pad in 0..140 {
            let p = "a".repeat(pad);
            let got = strip_json_controls(format!(r"{p}\b|\\b|\\\f{p}").as_bytes());
            assert_eq!(got, format!(r"{p}|\\b|\\{p}").as_bytes(), "{pad}");
        }
    }

    #[test]
    fn matches_the_char_filter_at_every_offset() {
        let atoms = [
            "a", " ", "\n", "\r", "\t", "\0", "\x1b", "\x7f", "\u{80}", "\u{9f}", "\u{a0}", "é",
            "京", "🚀",
        ];
        let mut seed = 1u64;
        for len in (0..300).cycle().take(30_000) {
            // Some rounds are dense with controls, to reach the all-dropped path.
            let atoms = if len % 3 == 0 {
                &atoms[4..10]
            } else {
                &atoms[..]
            };
            let s: String = (0..len)
                .map(|_| {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    atoms[(seed >> 33) as usize % atoms.len()]
                })
                .collect();
            let want: String = s.chars().filter(|&c| !is_control(c)).collect();
            assert_eq!(strip_controls(&s), want, "{s:?}");
        }
    }
}
