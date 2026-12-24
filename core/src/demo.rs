//! Embedded demo dataset (`testdata/demo.json` + `testdata/images/*.png`) for offline testing & screenshots.

use std::collections::HashMap;
use std::io::Read;
use std::sync::OnceLock;

use flate2::read::DeflateDecoder;
use serde::Deserialize;

use crate::model::{PR, PrDetail};

const DEMO_JSON_DEFLATE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/demo.json.deflate"));

#[derive(Clone, Debug, Deserialize)]
pub struct DemoEntry {
    pub pr: PR,
    pub detail: PrDetail,
    #[serde(default)]
    pub patch: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DemoData {
    #[serde(default)]
    #[allow(dead_code)]
    pub now: String,
    pub prs: Vec<DemoEntry>,
}

static DEMO_CACHE: OnceLock<DemoData> = OnceLock::new();

pub fn load_demo() -> &'static DemoData {
    DEMO_CACHE.get_or_init(decode_demo)
}

/// A fresh copy the caller owns, for one that changes it and keeps only that.
pub fn decode_demo() -> DemoData {
    let mut decoder = DeflateDecoder::new(DEMO_JSON_DEFLATE);
    let mut json = String::new();
    decoder
        .read_to_string(&mut json)
        .expect("embedded demo.json.deflate must decompress");
    let mut data: DemoData =
        serde_json::from_str(&json).expect("embedded testdata/demo.json must be valid JSON");
    // The desktop app only offers Reply and Resolve on threads that have an id.
    let threads = data
        .prs
        .iter_mut()
        .flat_map(|e| &mut e.detail.review_threads.nodes);
    for (i, t) in threads.enumerate() {
        t.id = format!("demo-thread-{i}");
    }
    data
}

pub fn demo_prs() -> Vec<PR> {
    load_demo().prs.iter().map(|e| e.pr.clone()).collect()
}

pub fn demo_entry_map() -> HashMap<String, &'static DemoEntry> {
    load_demo().prs.iter().map(|e| (e.pr.key(), e)).collect()
}

pub fn demo_image_bytes(name: &str) -> Option<&'static [u8]> {
    match name {
        "billing" => Some(include_bytes!("../testdata/images/billing.png")),
        "darkmode" => Some(include_bytes!("../testdata/images/darkmode.png")),
        "keyboard" => Some(include_bytes!("../testdata/images/keyboard.png")),
        "landing" => Some(include_bytes!("../testdata/images/landing.png")),
        "meeting" => Some(include_bytes!("../testdata/images/meeting.png")),
        "memory" => Some(include_bytes!("../testdata/images/memory.png")),
        "menubar" => Some(include_bytes!("../testdata/images/menubar.png")),
        "stats" => Some(include_bytes!("../testdata/images/stats.png")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_data_matches_the_file() {
        let value = |json: &str| serde_json::from_str::<serde_json::Value>(json).unwrap();
        let mut embedded = String::new();
        DeflateDecoder::new(DEMO_JSON_DEFLATE)
            .read_to_string(&mut embedded)
            .unwrap();
        assert_eq!(
            value(&embedded),
            value(include_str!("../testdata/demo.json"))
        );
    }

    #[test]
    fn test_demo_json_deserializes() {
        let data = load_demo();
        assert_eq!(data.prs.len(), 65);
        assert_eq!(data.prs[0].pr.number, 1428);
        assert!(!data.prs[0].patch.is_empty());
        let waiting: Vec<i64> = data
            .prs
            .iter()
            .filter(|e| !e.detail.runs_awaiting_approval().is_empty())
            .map(|e| e.pr.number)
            .collect();
        assert_eq!(waiting, vec![1403]);
        assert!(demo_image_bytes("memory").is_some());
        assert!(demo_image_bytes("stats").is_some());
    }
}
