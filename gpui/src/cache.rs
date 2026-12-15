//! Shared `~/.cache/sup` persistence (compatible with the Go TUI's `prs.json` and `meta.json`).

use std::fs;
use std::path::PathBuf;

use crate::github::{MetaCache, cache_dir, strip_json_controls};
use crate::model::PR;

pub fn prs_cache_path() -> PathBuf {
    cache_dir().join("prs.json")
}

pub fn meta_cache_path() -> PathBuf {
    cache_dir().join("meta.json")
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
