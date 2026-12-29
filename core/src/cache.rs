//! Shared `~/.cache/sup` persistence, per-PR disk cache, freshness rules, warm ordering, and pruning.
//! Both apps, and installs of the old Go app, read and write these files, so keep paths and JSON compatible.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::hash::BuildHasher;
use std::hash::{Hash, Hasher};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Utc};
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::github::{
    MetaCache, RepoLabel, ReviewerCandidate, cache_dir, decode_json, strip_json_controls,
};
use crate::model::{PR, PrDetail};

pub const HOVER_DELAY: Duration = Duration::from_millis(150);
pub const DETAIL_FRESH_FOR: Duration = Duration::from_secs(30);
pub const DETAIL_TRUST_UNCHANGED: Duration = Duration::from_secs(5 * 60);
pub const AUTO_REFRESH_EVERY: Duration = Duration::from_secs(2 * 60);
pub const FOCUS_REFRESH_AFTER: Duration = Duration::from_secs(30);
pub const DISK_CACHE_MAX_AGE: Duration = Duration::from_secs(14 * 24 * 60 * 60);
pub const WARM_CONCURRENCY: usize = 2;
pub const MAX_WARM_PRS: usize = 25;

/// A cache file with stray ASCII control bytes (all but `\t\n\r`) dropped. Read whole:
/// serde parses a slice several times faster than it pulls bytes through a reader.
fn read_clean_json(path: &Path) -> Option<Vec<u8>> {
    let mut data = fs::read(path).ok()?;
    let stray = |b: u8| (b < 0x20) & (b != b'\t') & (b != b'\n') & (b != b'\r');
    if data.iter().fold(false, |any, &b| any | stray(b)) {
        data.retain(|&b| !stray(b));
    }
    Some(data)
}

/// Hints macOS `libmalloc` to return freed empty large/small pages back to the OS immediately
/// after background warming or closing large diffs, keeping physical footprint low.
#[cfg(target_os = "macos")]
pub fn release_unused_memory() {
    unsafe extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
    }
    unsafe {
        let _ = malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn release_unused_memory() {}

pub fn prs_cache_path() -> PathBuf {
    cache_dir().join("prs.json")
}

pub fn meta_cache_path() -> PathBuf {
    cache_dir().join("meta.json")
}

pub fn pr_disk_cache_path(key: &str) -> PathBuf {
    let name = key.replace(['/', '#'], "_");
    cache_dir().join("prs").join(format!("{name}.json"))
}

pub fn load_cached_prs() -> Option<Vec<PR>> {
    let data = fs::read(prs_cache_path()).ok()?;
    let cleaned = strip_json_controls(&data);
    decode_json(&cleaned).ok()
}

pub fn save_cached_prs(prs: &[PR]) {
    let Ok(data) = serde_json::to_vec(prs) else {
        return;
    };
    let path = prs_cache_path();
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, data).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

pub fn load_cached_meta() -> Option<MetaCache> {
    let data = fs::read(meta_cache_path()).ok()?;
    serde_json::from_slice::<MetaCache>(&data).ok()
}

pub fn save_cached_meta(meta: &MetaCache) {
    let Ok(data) = serde_json::to_vec(meta) else {
        return;
    };
    let path = meta_cache_path();
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, data).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

pub fn people_cache_path(owner: &str) -> PathBuf {
    let safe = PathBuf::from(owner)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "org".to_string());
    cache_dir().join("people").join(format!("{safe}.json"))
}

pub fn load_cached_people(owner: &str) -> Vec<ReviewerCandidate> {
    let Ok(data) = fs::read(people_cache_path(owner)) else {
        return Vec::new();
    };
    serde_json::from_slice::<Vec<ReviewerCandidate>>(&data).unwrap_or_default()
}

pub fn save_cached_people(owner: &str, cands: &[ReviewerCandidate]) {
    let Ok(data) = serde_json::to_vec(cands) else {
        return;
    };
    let path = people_cache_path(owner);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, data);
}

/// The repository's labels as last fetched; `repo` is "owner/name".
fn labels_cache_path(repo: &str) -> PathBuf {
    let name = repo.replace('/', "_");
    cache_dir().join("labels").join(format!("{name}.json"))
}

pub fn load_cached_labels(repo: &str) -> Option<Vec<RepoLabel>> {
    serde_json::from_slice(&fs::read(labels_cache_path(repo)).ok()?).ok()
}

pub fn save_cached_labels(repo: &str, labels: &[RepoLabel]) {
    let Ok(data) = serde_json::to_vec(labels) else {
        return;
    };
    let path = labels_cache_path(repo);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, data);
}

/// Hashes raw PR detail JSON, skipping `"bodyHTML":"..."` (whose signed URLs rotate every fetch).
/// Storing a 64-bit hash instead of the full JSON string saves tens of megabytes across warmed PRs.
pub fn detail_fingerprint(raw: &[u8]) -> u64 {
    const KEY: &[u8] = br#""bodyHTML":""#;
    let finder = memchr::memmem::Finder::new(KEY);
    let mut h = hasher();
    let (mut hashed, mut from) = (0, 0);
    while let Some(at) = finder.find(&raw[from..]) {
        let start = from + at;
        match json_string_end(raw, start + KEY.len()) {
            Some(end) => {
                h.write(&raw[hashed..start]);
                (hashed, from) = (end, end);
            }
            None => from = start + 1,
        }
    }
    h.write(&raw[hashed..]);
    h.finish()
}

/// The index after the quote closing the string whose content starts at `i`.
fn json_string_end(b: &[u8], mut i: usize) -> Option<usize> {
    loop {
        i += memchr::memchr2(b'"', b'\\', b.get(i..)?)?;
        if b[i] == b'"' {
            return Some(i + 1);
        }
        if *b.get(i + 1)? == b'\n' {
            return None;
        }
        i += 2;
    }
}

pub fn str_hash(s: &str) -> u64 {
    let mut h = hasher();
    s.hash(&mut h);
    h.finish()
}

/// Both hashes only tell this run whether something changed; neither is stored.
fn hasher() -> impl Hasher {
    foldhash::quality::FixedState::default().build_hasher()
}

/// Lightweight metadata-only per-PR cache entry (~96 bytes).
/// Heavy payloads (`PrDetail`, parsed `DiffFile`s) live in bounded LRU caches, while raw JSON
/// and raw unified diff strings live solely on SSD in `~/.cache/sup/prs/`.
#[derive(Clone, Default)]
pub struct PrCacheEntry {
    pub has_detail: bool,
    pub detail_updated_at: Option<DateTime<Utc>>,
    pub detail_fp: u64,
    pub detail_at: Option<DateTime<Utc>>,
    pub detail_fetched_instant: Option<Instant>,
    pub detail_pending: bool,

    pub has_patch: bool,
    pub patch_hash: u64,
    pub head: String,
    pub patch_pending: bool,
    pub parsing: bool,
}

impl PrCacheEntry {
    pub fn detail_fresh(&self, pr: &PR) -> bool {
        if !self.has_detail {
            return false;
        }
        let age = self
            .detail_fetched_instant
            .map(|t| t.elapsed())
            .or_else(|| {
                self.detail_at
                    .and_then(|dt| Utc::now().signed_duration_since(dt).to_std().ok())
            })
            .unwrap_or(Duration::MAX);

        if age < DETAIL_FRESH_FOR {
            return true;
        }
        pr.updated_at.is_some()
            && self.detail_updated_at == pr.updated_at
            && age < DETAIL_TRUST_UNCHANGED
    }

    pub fn patch_fresh(&self, pr: &PR) -> bool {
        self.has_patch && !pr.head_ref_oid.is_empty() && self.head == pr.head_ref_oid
    }
}

pub struct LoadedDiskCache {
    pub detail: Option<Arc<PrDetail>>,
    pub fp: u64,
    pub detail_at: Option<DateTime<Utc>>,
    pub has_patch: bool,
    pub head: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiskDetailOnly {
    #[serde(default)]
    detail: Option<Box<RawValue>>,
    #[serde(default)]
    detail_at: Option<DateTime<Utc>>,
    #[serde(default)]
    patch: Option<IgnoredAny>,
    #[serde(default)]
    head: String,
}

/// Reads PR detail + head metadata from disk, without building the multi-MB `patch` string.
pub fn read_pr_disk_cache(key: &str) -> Option<LoadedDiskCache> {
    let data = read_clean_json(&pr_disk_cache_path(key))?;
    let de: DiskDetailOnly = decode_json(&data).ok()?;
    // Raw control bytes are gone already; escaped ones (\u001b) need the full strip.
    let raw = &strip_json_controls(de.detail.as_ref().map_or(b"", |rv| rv.get().as_bytes()))[..];
    let fp = if raw.is_empty() {
        0
    } else {
        detail_fingerprint(raw)
    };
    let detail = if !raw.is_empty() {
        decode_json::<PrDetail>(raw).ok().map(Arc::new)
    } else {
        None
    };
    let has_patch = !de.head.is_empty() || de.patch.is_some();
    Some(LoadedDiskCache {
        detail,
        fp,
        detail_at: de.detail_at,
        has_patch,
        head: de.head,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiskPatchOnly {
    #[serde(default)]
    patch: String,
    #[serde(default)]
    head: String,
}

/// Reads only the cached unified diff string and head SHA (skips `detail` completely).
pub fn read_pr_disk_patch(key: &str) -> Option<(String, String, u64)> {
    let data = read_clean_json(&pr_disk_cache_path(key))?;
    let de: DiskPatchOnly = decode_json(&data).ok()?;
    if de.patch.is_empty() && de.head.is_empty() {
        return None;
    }
    let h = str_hash(&de.patch);
    Some((de.patch, de.head, h))
}

/// Lightweight disk cache header for background warm checks (never allocates the `patch` or full `detail`).
pub struct DiskCacheMeta {
    pub has_detail: bool,
    pub detail_updated_at: Option<DateTime<Utc>>,
    pub detail_fp: u64,
    pub detail_at: Option<DateTime<Utc>>,
    pub has_patch: bool,
    pub head: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PartialDetailUpdated {
    #[serde(default)]
    updated_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiskMetaOnly {
    #[serde(default)]
    detail: Option<PartialDetailUpdated>,
    #[serde(default)]
    detail_at: Option<DateTime<Utc>>,
    #[serde(default)]
    patch: Option<IgnoredAny>,
    #[serde(default)]
    head: String,
}

pub fn read_pr_disk_meta(key: &str) -> Option<DiskCacheMeta> {
    let data = read_clean_json(&pr_disk_cache_path(key))?;
    let de: DiskMetaOnly = decode_json(&data).ok()?;
    let has_detail = de.detail.is_some();
    let detail_updated_at = de.detail.and_then(|d| d.updated_at);
    let has_patch = !de.head.is_empty() || de.patch.is_some();
    Some(DiskCacheMeta {
        has_detail,
        detail_updated_at,
        detail_fp: 0,
        detail_at: de.detail_at,
        has_patch,
        head: de.head,
    })
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiskCacheRawEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<Box<RawValue>>,
    #[serde(default)]
    detail_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    patch: Option<Box<RawValue>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    head: String,
}

/// Merges updated detail and/or patch fields into `~/.cache/sup/prs/<key>.json` atomically,
/// serialized with a lock so concurrent detail + patch fetches never clobber each other or
/// share a `.tmp` path, while keeping untouched fields as raw JSON.
pub fn update_pr_disk_cache(
    key: &str,
    new_detail_raw: Option<&[u8]>,
    new_detail_at: Option<DateTime<Utc>>,
    new_patch: Option<&str>,
    new_head: Option<&str>,
) {
    static DISK_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let _guard = DISK_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap();
    let path = pr_disk_cache_path(key);
    let mut entry = if new_detail_raw.is_none() || new_patch.is_none() {
        read_clean_json(&path)
            .and_then(|data| decode_json::<DiskCacheRawEntry>(&data).ok())
            .unwrap_or(DiskCacheRawEntry {
                detail: None,
                detail_at: None,
                patch: None,
                head: String::new(),
            })
    } else {
        DiskCacheRawEntry {
            detail: None,
            detail_at: None,
            patch: None,
            head: String::new(),
        }
    };

    if let Some(raw) = new_detail_raw
        && !raw.is_empty()
        && let Ok(s) = std::str::from_utf8(raw)
        && let Ok(rv) = RawValue::from_string(s.to_string())
    {
        entry.detail = Some(rv);
        if new_detail_at.is_some() {
            entry.detail_at = new_detail_at;
        }
    }
    if let Some(p) = new_patch {
        if p.is_empty() {
            entry.patch = None;
        } else if let Ok(json_str) = serde_json::to_string(p)
            && let Ok(rv) = RawValue::from_string(json_str)
        {
            entry.patch = Some(rv);
        }
    }
    if let Some(h) = new_head
        && !h.is_empty()
    {
        entry.head = h.to_string();
    }

    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.{seq}.tmp"));
    let wrote = File::create(&tmp).ok().and_then(|f| {
        let mut w = BufWriter::with_capacity(64 * 1024, f);
        serde_json::to_writer(&mut w, &entry).ok()?;
        w.flush().ok()
    });
    if wrote.is_some() {
        let _ = fs::rename(&tmp, &path);
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

/// Orders PRs for background warm-up, nearest the cursor first, keeping at most `limit`.
pub fn build_warm_queue(
    all_prs: &[PR],
    filtered: &[PR],
    cursor: usize,
    limit: usize,
) -> VecDeque<PR> {
    let pos: HashMap<String, usize> = filtered
        .iter()
        .enumerate()
        .map(|(i, pr)| (pr.key(), i))
        .collect();
    let mut queue = all_prs.to_vec();
    let fallback = all_prs.len() + 1;
    queue.sort_by_key(|pr| {
        pos.get(&pr.key())
            .map(|&i| i.abs_diff(cursor))
            .unwrap_or(fallback)
    });
    queue.truncate(limit);
    VecDeque::from(queue)
}

/// Deletes cached PRs and images older than `DISK_CACHE_MAX_AGE` (14 days).
pub fn prune_disk_caches() {
    let now = SystemTime::now();
    for subdir in ["prs", "img"] {
        let dir = cache_dir().join(subdir);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata()
                && let Ok(modified) = meta.modified()
                && let Ok(age) = now.duration_since(modified)
                && age > DISK_CACHE_MAX_AGE
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Owner, Pull, Repository};

    fn make_pr(num: i64) -> PR {
        PR::from(Pull {
            number: num,
            repository: Repository {
                name: "sup".into(),
                owner: Owner {
                    login: "acme".into(),
                },
            },
            ..Default::default()
        })
    }

    #[test]
    fn test_detail_fingerprint_ignores_signed_body_html() {
        let a = br#"{"title":"Hi","bodyHTML":"<img src=\"https://x?sig=111\">","state":"OPEN"}"#;
        let b = br#"{"title":"Hi","bodyHTML":"<img src=\"https://x?sig=999\">","state":"OPEN"}"#;
        assert_eq!(detail_fingerprint(a), detail_fingerprint(b));

        let c = br#"{"title":"Changed","bodyHTML":"","state":"OPEN"}"#;
        assert_ne!(detail_fingerprint(a), detail_fingerprint(c));
    }

    #[test]
    fn test_warm_queue_orders_nearest_cursor_first() {
        let prs: Vec<PR> = (1..=6).map(make_pr).collect();
        let filtered = vec![
            prs[0].clone(),
            prs[1].clone(),
            prs[2].clone(),
            prs[3].clone(),
        ];
        // Cursor at index 2 (PR #3): order should be #3, then #2/#4, then #1, then filtered-out #5/#6
        let q = build_warm_queue(&prs, &filtered, 2, MAX_WARM_PRS);
        let nums: Vec<i64> = q.iter().map(|p| p.number).collect();
        assert_eq!(nums[0], 3);
        assert!(nums[1..=2].contains(&2) && nums[1..=2].contains(&4));
        assert_eq!(nums[3], 1);
        assert!(nums[4..].contains(&5) && nums[4..].contains(&6));
    }

    #[test]
    fn test_pr_cache_freshness() {
        let mut pr = make_pr(42);
        pr.head_ref_oid = "abc123".into();
        let now = Utc::now();
        pr.updated_at = Some(now);

        let mut entry = PrCacheEntry::default();
        assert!(!entry.detail_fresh(&pr));
        assert!(!entry.patch_fresh(&pr));

        entry.has_detail = true;
        entry.detail_updated_at = Some(now);
        entry.detail_fetched_instant = Some(Instant::now());
        assert!(entry.detail_fresh(&pr));

        entry.has_patch = true;
        entry.head = "abc123".into();
        assert!(entry.patch_fresh(&pr));

        pr.head_ref_oid = "def456".into();
        assert!(!entry.patch_fresh(&pr));
    }
}
