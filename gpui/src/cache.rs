//! Shared `~/.cache/sup` persistence, per-PR disk cache, freshness rules, warm ordering, and pruning.
//! File paths and JSON schemas match the Go TUI (`main.go`, `prcache.go`, `warm.go`, `picker.go`)
//! so `sup` and `sup-gpui` share `~/.cache/sup` seamlessly.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::diffparse::DiffFile;
use crate::github::{MetaCache, ReviewerCandidate, cache_dir, strip_json_controls};
use crate::model::{PR, PrDetail};

pub const HOVER_DELAY: Duration = Duration::from_millis(150);
pub const DETAIL_FRESH_FOR: Duration = Duration::from_secs(30);
pub const DETAIL_TRUST_UNCHANGED: Duration = Duration::from_secs(5 * 60);
pub const AUTO_REFRESH_EVERY: Duration = Duration::from_secs(2 * 60);
pub const FOCUS_REFRESH_AFTER: Duration = Duration::from_secs(30);
pub const DISK_CACHE_MAX_AGE: Duration = Duration::from_secs(14 * 24 * 60 * 60);
pub const WARM_CONCURRENCY: usize = 6;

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
    serde_json::from_slice::<Vec<PR>>(&cleaned).ok()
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

/// Strips `"bodyHTML":"..."` (whose signed image URLs rotate every fetch) for change detection.
pub fn detail_fingerprint(raw: &[u8]) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r#""bodyHTML":"(?:[^"\\]|\\.)*""#).unwrap());
    let s = String::from_utf8_lossy(raw);
    re.replace_all(&s, "").into_owned()
}

/// On-disk PR cache file format (matches Go's `diskCacheEntry` in `prcache.go`).
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskCacheEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Box<RawValue>>,
    #[serde(default)]
    pub detail_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub patch: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub head: String,
}

#[derive(Clone, Default)]
pub struct PrCacheEntry {
    pub detail: Option<Arc<PrDetail>>,
    pub detail_raw: Vec<u8>,
    pub detail_fp: String,
    pub detail_at: Option<DateTime<Utc>>,
    pub detail_fetched_instant: Option<Instant>,
    pub detail_pending: bool,

    pub patch: String,
    pub has_patch: bool,
    pub head: String,
    pub patch_pending: bool,
    pub files: Option<Arc<Vec<DiffFile>>>,
    pub parsing: bool,
}

impl PrCacheEntry {
    pub fn detail_fresh(&self, pr: &PR) -> bool {
        let Some(detail) = &self.detail else {
            return false;
        };
        let age = self
            .detail_fetched_instant
            .map(|t| t.elapsed())
            .or_else(|| {
                self.detail_at.and_then(|dt| {
                    Utc::now()
                        .signed_duration_since(dt)
                        .to_std()
                        .ok()
                })
            })
            .unwrap_or(Duration::MAX);

        if age < DETAIL_FRESH_FOR {
            return true;
        }
        pr.updated_at.is_some()
            && detail.updated_at == pr.updated_at
            && age < DETAIL_TRUST_UNCHANGED
    }

    pub fn patch_fresh(&self, pr: &PR) -> bool {
        self.has_patch && !pr.head_ref_oid.is_empty() && self.head == pr.head_ref_oid
    }
}

pub struct LoadedDiskCache {
    pub detail: Option<Arc<PrDetail>>,
    pub raw: Vec<u8>,
    pub fp: String,
    pub detail_at: Option<DateTime<Utc>>,
    pub patch: String,
    pub head: String,
}

pub fn read_pr_disk_cache(key: &str) -> Option<LoadedDiskCache> {
    let data = fs::read(pr_disk_cache_path(key)).ok()?;
    let cleaned = strip_json_controls(&data);
    let de: DiskCacheEntry = serde_json::from_slice(&cleaned).ok()?;
    let raw = de
        .detail
        .as_ref()
        .map(|rv| rv.get().as_bytes().to_vec())
        .unwrap_or_default();
    let fp = detail_fingerprint(&raw);
    let detail = if !raw.is_empty() {
        serde_json::from_slice::<PrDetail>(&raw).ok().map(Arc::new)
    } else {
        None
    };
    Some(LoadedDiskCache {
        detail,
        raw,
        fp,
        detail_at: de.detail_at,
        patch: de.patch,
        head: de.head,
    })
}

pub fn save_pr_disk_cache(
    key: &str,
    detail_raw: &[u8],
    detail_at: Option<DateTime<Utc>>,
    patch: &str,
    head: &str,
) {
    let detail = if !detail_raw.is_empty() {
        std::str::from_utf8(detail_raw)
            .ok()
            .and_then(|s| RawValue::from_string(s.to_string()).ok())
    } else {
        None
    };
    let entry = DiskCacheEntry {
        detail,
        detail_at,
        patch: patch.to_string(),
        head: head.to_string(),
    };
    let Ok(bytes) = serde_json::to_vec(&entry) else {
        return;
    };
    let path = pr_disk_cache_path(key);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, bytes).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

/// Orders all PRs for background warm-up by distance from the cursor (visible filtered PRs first).
pub fn build_warm_queue(all_prs: &[PR], filtered: &[PR], cursor: usize) -> Vec<PR> {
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
    queue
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
    use crate::model::{Owner, Repository};

    fn make_pr(num: i64) -> PR {
        PR {
            number: num,
            repository: Repository {
                name: "sup".into(),
                owner: Owner {
                    login: "acme".into(),
                },
            },
            ..Default::default()
        }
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
        let filtered = vec![prs[0].clone(), prs[1].clone(), prs[2].clone(), prs[3].clone()];
        // Cursor at index 2 (PR #3): order should be #3, then #2/#4, then #1, then filtered-out #5/#6
        let q = build_warm_queue(&prs, &filtered, 2);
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

        entry.detail = Some(Arc::new(PrDetail {
            updated_at: Some(now),
            ..Default::default()
        }));
        entry.detail_fetched_instant = Some(Instant::now());
        assert!(entry.detail_fresh(&pr));

        entry.has_patch = true;
        entry.head = "abc123".into();
        assert!(entry.patch_fresh(&pr));

        pr.head_ref_oid = "def456".into();
        assert!(!entry.patch_fresh(&pr));
    }
}
