//! `--demo`: the shared sample PRs, with actions that stick but never reach GitHub.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::Value;
use sup_core::demo::{DemoData, DemoEntry, decode_demo};
use sup_core::github::{FileByteSizes, PrStub, ReviewerCandidate};
use sup_core::model::{Actor, PR, PrDetail, RowReview};

use crate::app::BinarySizes;
use crate::picker;

pub const USER: &str = "mchen-dev";
pub const ORG: &str = "kestrel-labs";

/// What the user did to each PR this session, by PR key.
static ACTIONS: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);

type ReviewerChange = (Vec<String>, Vec<String>);
static REVIEWERS: LazyLock<Mutex<HashMap<String, ReviewerChange>>> =
    LazyLock::new(Default::default);

/// The sample data moved up to now, so "2h ago" stays true.
static DATA: LazyLock<Vec<DemoEntry>> = LazyLock::new(|| {
    let data = source();
    let shift = DateTime::parse_from_rfc3339(&data.now)
        .map(|t| Utc::now() - t.with_timezone(&Utc))
        .unwrap_or_default();
    data.prs.into_iter().map(|e| shifted(e, shift)).collect()
});

#[cfg(debug_assertions)]
fn source() -> DemoData {
    // Lets parity checks feed another build's sample data through this UI.
    if let Ok(path) = std::env::var("SUP_DEMO_DATA") {
        let json = std::fs::read_to_string(&path).expect("SUP_DEMO_DATA is readable");
        return serde_json::from_str(&json).expect("SUP_DEMO_DATA is demo JSON");
    }
    decode_demo()
}

#[cfg(not(debug_assertions))]
fn source() -> DemoData {
    decode_demo()
}

/// Moves every timestamp in the entry.
fn shifted(mut e: DemoEntry, by: TimeDelta) -> DemoEntry {
    let mv = |t: &mut Option<DateTime<Utc>>| *t = t.map(|t| t + by);
    mv(&mut e.pr.updated_at);
    // Auto-merge stays raw JSON on list rows.
    if let Some(Value::String(at)) =
        e.pr.auto_merge_request
            .as_mut()
            .and_then(|a| a.get_mut("enabledAt"))
        && let Ok(t) = DateTime::parse_from_rfc3339(at)
    {
        *at = (t.with_timezone(&Utc) + by).to_rfc3339();
    }
    let d = &mut e.detail;
    mv(&mut d.created_at);
    mv(&mut d.updated_at);
    d.comments
        .nodes
        .iter_mut()
        .for_each(|c| mv(&mut c.created_at));
    d.reviews
        .nodes
        .iter_mut()
        .for_each(|r| mv(&mut r.submitted_at));
    for t in &mut d.review_threads.nodes {
        t.comments
            .nodes
            .iter_mut()
            .for_each(|c| mv(&mut c.created_at));
    }
    for c in &mut d.all_commits.nodes {
        mv(&mut c.commit.committed_date);
    }
    e
}

pub fn record(pr: &PR, action: &str) {
    ACTIONS.lock().unwrap().insert(pr.key(), action.to_string());
}

/// Adds to the reviewers requested and removed on a PR.
pub fn record_reviewers(pr: &PR, add: &[String], remove: &[String]) {
    let mut map = REVIEWERS.lock().unwrap();
    let (added, removed) = map.entry(pr.key()).or_default();
    added.retain(|id| !remove.contains(id));
    removed.retain(|id| !add.contains(id));
    added.extend_from_slice(add);
    removed.extend_from_slice(remove);
}

/// PRs whose held workflows were approved.
static WORKFLOWS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

pub fn approve_workflows(pr: &PR) {
    WORKFLOWS.lock().unwrap().insert(pr.key());
}

/// Made-up sizes: old files are half the size of new ones.
pub fn binary_sizes(files: &[(String, String, String, String)]) -> BinarySizes {
    files
        .iter()
        .map(|(path, _, _, status)| {
            let after = 1000 * path.len() as u64;
            let sizes = FileByteSizes {
                before: (status != "added").then_some(after / 2),
                after: (status != "deleted").then_some(after),
            };
            (path.clone(), sizes)
        })
        .collect()
}

fn reviewer_changes(key: &str) -> ReviewerChange {
    REVIEWERS
        .lock()
        .unwrap()
        .get(key)
        .cloned()
        .unwrap_or_default()
}

fn action(key: &str) -> String {
    ACTIONS
        .lock()
        .unwrap()
        .get(key)
        .cloned()
        .unwrap_or_default()
}

fn gone(pr: &PR) -> bool {
    matches!(action(&pr.key()).as_str(), "merged" | "closed")
}

fn find(pr: &PR) -> Option<&'static DemoEntry> {
    DATA.iter().find(|e| e.pr.same(pr))
}

/// Applies what was done to a PR earlier in the session to its list row.
fn acted(mut pr: PR) -> PR {
    let action = action(&pr.key());
    match action.as_str() {
        "approve" | "request-changes" => {
            let state = if action == "approve" {
                "APPROVED"
            } else {
                "CHANGES_REQUESTED"
            };
            pr.review_decision = Some(state.to_string());
            pr.is_draft = false;
            pr.review_requests = Default::default();
            pr.reviews.nodes = vec![RowReview {
                author: Some(Actor { login: USER.into() }),
                state: state.to_string(),
            }];
        }
        "draft" => pr.is_draft = true,
        "ready" => pr.is_draft = false,
        "auto" => pr.auto_merge_request = Some(serde_json::json!({})),
        _ => {}
    }
    let (add, remove) = reviewer_changes(&pr.key());
    picker::change_row_reviewers(&mut pr, &add, &remove);
    pr
}

/// Every open sample PR, as discovery would list it.
pub fn stubs() -> Vec<PrStub> {
    DATA.iter()
        .filter(|e| !gone(&e.pr))
        .map(|e| PrStub {
            number: e.pr.number,
            updated_at: e.pr.updated_at,
            head_ref_oid: e.pr.head_ref_oid.clone(),
            title: e.pr.title.clone(),
            head_ref_name: e.pr.head_ref_name.clone(),
            is_draft: e.pr.is_draft,
            author: e.pr.author.clone(),
            repository: e.pr.repository.clone(),
        })
        .collect()
}

pub fn rows(prs: &[PR]) -> Vec<PR> {
    prs.iter()
        .filter_map(find)
        .map(|e| acted(e.pr.clone()))
        .collect()
}

pub fn detail(pr: &PR) -> Option<PrDetail> {
    let mut d = find(pr)?.detail.clone();
    let row = acted(find(pr)?.pr.clone());
    d.is_draft = row.is_draft;
    if WORKFLOWS.lock().unwrap().contains(&pr.key()) {
        d.queue_approved_runs();
    }
    let (add, remove) = reviewer_changes(&pr.key());
    picker::change_detail_reviewers(&mut d, &add, &remove);
    match action(&pr.key()).as_str() {
        "merged" => d.state = "MERGED".into(),
        "closed" => d.state = "CLOSED".into(),
        "approve" | "request-changes" => {
            d.review_decision = row.review_decision.clone();
            d.reviews.nodes.push(
                serde_json::from_value(serde_json::json!({
                    "author": {"login": USER},
                    "state": row.review_decision,
                    "body": "",
                    "submittedAt": Utc::now(),
                }))
                .ok()?,
            );
        }
        _ => {}
    }
    Some(d)
}

pub fn patch(pr: &PR) -> String {
    find(pr).map(|e| e.patch.clone()).unwrap_or_default()
}

pub fn people() -> Vec<ReviewerCandidate> {
    let person = |id: &str, name: &str| ReviewerCandidate {
        id: id.into(),
        name: name.into(),
        team: id.contains('/'),
        suggested: id == "aparker",
    };
    vec![
        person("aparker", "Alex Parker"),
        person("tnguyen-eng", "Thanh Nguyen"),
        person("dwalsh", "Declan Walsh"),
        person("elena-k", "Elena Kovaleva"),
        person("kestrel-labs/core-audio", "Core Audio"),
        person("kestrel-labs/infra", "Infra"),
    ]
}

#[cfg(test)]
pub fn reset() {
    ACTIONS.lock().unwrap().clear();
    REVIEWERS.lock().unwrap().clear();
    WORKFLOWS.lock().unwrap().clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_times_are_recent() {
        let newest = DATA.iter().filter_map(|e| e.pr.updated_at).max().unwrap();
        let age = Utc::now() - newest;
        assert!(age < TimeDelta::days(1) && age > TimeDelta::zero(), "{age}");
    }
}

#[cfg(test)]
mod shift_tests {
    use super::*;
    use sup_core::demo::load_demo;

    fn shift_json(v: &mut Value, by: TimeDelta) {
        match v {
            Value::Object(m) => {
                for (k, v) in m {
                    match v {
                        Value::String(s) if k.ends_with("At") || k.ends_with("Date") => {
                            if let Ok(t) = DateTime::parse_from_rfc3339(s) {
                                *s = (t.with_timezone(&Utc) + by).to_rfc3339();
                            }
                        }
                        v => shift_json(v, by),
                    }
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|v| shift_json(v, by)),
            _ => {}
        }
    }

    #[test]
    fn moves_every_timestamp_the_sample_data_has() {
        let by = TimeDelta::seconds(12345);
        for e in &load_demo().prs {
            let got = shifted(e.clone(), by);
            let mut pr = serde_json::to_value(&e.pr).unwrap();
            let mut detail = serde_json::to_value(&e.detail).unwrap();
            shift_json(&mut pr, by);
            shift_json(&mut detail, by);
            assert_eq!(got.pr, serde_json::from_value(pr).unwrap());
            assert_eq!(got.detail, serde_json::from_value(detail).unwrap());
            assert_eq!(got.patch, e.patch);
        }
    }
}
