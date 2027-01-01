//! Per-PR evidence shared by every display. The network lock can be held for
//! seconds. This separate lock only covers local publication and ordering.
use super::*;
use std::path::PathBuf;
use support::*;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
pub enum Action {
    Create,
    Close,
    Reopen,
    Merge,
    Push(String),
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Record {
    local: Option<(f64, Action)>,
    github: Option<V>,
    #[serde(default)]
    receipts: Vec<String>,
}

pub struct Publication {
    _lock: std::fs::File,
}

pub fn publication() -> App<Publication> {
    let dir = state("rex-attention").join("observations");
    private(&dir)?;
    Ok(Publication {
        _lock: lock(&dir.join("publish.lock"), true)?,
    })
}
fn path(url: &str) -> PathBuf {
    state("rex-attention")
        .join("observations")
        .join(hash(&url.to_ascii_lowercase()))
}
fn load(url: &str) -> App<Record> {
    let file = path(url);
    if !file.try_exists()? {
        return Ok(Record::default());
    }
    Ok(serde_json::from_value(read_json(&file)?)?)
}
fn stamp(pr: &V) -> f64 {
    pr["githubObservedAt"].as_f64().unwrap_or_default()
}

impl Record {
    fn observe(&mut self, pr: &V) -> bool {
        if yes(&pr["incomplete"])
            || yes(&pr["stale"])
            || stamp(pr) <= self.github.as_ref().map_or(0., stamp)
        {
            return false;
        }
        self.github = Some(pr.clone());
        true
    }
    fn predict(&mut self, at: f64, action: Action) -> bool {
        if self.local.as_ref().is_some_and(|(prior, _)| at <= *prior)
            || self.github.as_ref().is_some_and(|p| stamp(p) >= at)
        {
            return false;
        }
        self.local = Some((at, action));
        true
    }
    fn display(&self, pr: &mut V) {
        if let Some(latest) = &self.github {
            if stamp(latest) > crate::github::lookup_at(pr).unwrap_or_default() {
                let partial = yes(&pr["incomplete"]);
                // Retain the close boundary across a shared observation.
                *pr = crate::github::publish(latest, Some(pr), 0.);
                if partial {
                    pr["incomplete"] = json!(true);
                    pr["readyToMerge"] = json!(false);
                }
            }
        }
        let Some((at, action)) = &self.local else {
            return;
        };
        if stamp(pr) > *at {
            return;
        }
        let state = match action {
            Action::Create | Action::Reopen => "OPEN",
            Action::Merge => "MERGED",
            Action::Close => "CLOSED",
            Action::Push(_) if pr["state"] != "OPEN" => return,
            Action::Push(_) => "OPEN",
        };
        let head = match action {
            Action::Push(sha) => json!(sha),
            Action::Create | Action::Reopen | Action::Merge | Action::Close => {
                pr["headRefOid"].clone()
            }
        };
        *pr = json!({"url":pr["url"],"number":pr["number"],"title":pr["title"],"createdAt":pr["createdAt"],
            "baseRefName":pr["baseRefName"],"headRefName":pr["headRefName"],"isCrossRepository":pr["isCrossRepository"],"headRefOid":head,
            "state":state,"localAt":at,"readyToMerge":false,"checksState":"UNKNOWN","ci":"CI ?","review":"Review ?"});
    }
}

impl Publication {
    // A request that started before a local event
    // can update historical evidence but cannot overwrite the local prediction.
    pub fn record(&self, url: &str, at: f64, action: Action, receipt: Option<&str>) -> App<()> {
        let mut r = load(url)?;
        if let Some(id) = receipt.filter(|id| !id.is_empty()) {
            let digest = hash(id);
            if r.receipts.contains(&digest) {
                return Ok(());
            }
            r.receipts.insert(0, digest);
            r.receipts.truncate(32);
        }
        if r.predict(at, action) {
            atomic(&path(url), serde_json::to_vec(&r)?)?;
        }
        Ok(())
    }
    pub fn publish(&self, pr: &mut V) -> App<()> {
        let url = field(pr, "url")?.to_owned();
        let mut r = load(&url)?;
        if r.observe(pr) {
            atomic(&path(&url), serde_json::to_vec(&r)?)?;
        }
        r.display(pr);
        Ok(())
    }
    pub fn current(&self, url: &str, started: f64) -> App<bool> {
        let r = load(url)?;
        Ok(r.local.is_none_or(|(at, _)| started > at)
            && r.github.as_ref().is_none_or(|p| started >= stamp(p)))
    }
}
pub fn overlay(data: &mut V) -> App<()> {
    let stale = yes(&data["stale"]);
    if let Some(prs) = data["prs"].as_array_mut() {
        let mut changed = false;
        for pr in prs.iter_mut() {
            let expired = crate::github::expire_closed_detail(pr);
            let before = (stamp(pr), pr["localAt"].as_f64());
            load(string(&pr["url"]))?.display(pr);
            if expired || before != (stamp(pr), pr["localAt"].as_f64()) || yes(&pr["localAt"]) {
                pr["status"] = json!(pulls::status(pr, stale));
                changed = true;
            }
        }
        if changed {
            data["status"] = json!(pulls::aggregate(prs, stale));
        }
    }
    Ok(())
}

#[test]
fn partial_lookup_blocks_older_ready_data_without_becoming_authoritative() {
    let mut record = Record::default();
    let ready = json!({"url":"pr","state":"OPEN","headRefOid":"a","githubObservedAt":10,
        "readyToMerge":true,"checksState":"PASSED","mergeable":"MERGEABLE",
        "mergeStateStatus":"CLEAN","reviewPending":false,"isDraft":false});
    assert!(record.observe(&ready));
    let mut partial = json!({"url":"pr","state":"OPEN","githubLookupAt":11,"incomplete":true});
    assert!(!record.observe(&partial));
    record.display(&mut partial);
    assert!(partial["headRefOid"].is_null());
    assert_eq!(crate::priority::pull(&partial, false).hint, "Refresh PR");
    assert_eq!(record.github.as_ref(), Some(&ready));

    let mut closed = json!({"url":"pr","state":"CLOSED","githubLookupAt":9});
    record.display(&mut closed);
    assert_eq!(closed["rexClosedAt"], 9.);
    assert_eq!(crate::priority::pull(&closed, false).hint, "Merge ready");
}

#[test]
fn local_event_order_survives_restart_and_partial_failures() {
    let mut r = Record::default();
    let mut pr = json!({"url":"url","githubObservedAt":10,"state":"OPEN","checksState":"PASSED",
        "reviewDecision":"APPROVED","mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","readyToMerge":true});
    assert!(r.observe(&pr));
    assert!(r.predict(12., Action::Push("new".into())));
    assert!(!r.predict(12., Action::Close));
    assert!(!r.predict(11., Action::Close));
    pr["githubObservedAt"] = json!(11);
    assert!(r.observe(&pr));
    let mut r: Record = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    r.display(&mut pr);
    assert_eq!(pr["headRefOid"], "new");
    for key in [
        "mergeable",
        "reviewDecision",
        "mergeStateStatus",
        "githubObservedAt",
    ] {
        assert!(pr[key].is_null())
    }
    assert_eq!(pr["checksState"], "UNKNOWN");
    assert!(!r.observe(&json!({"githubObservedAt":14,"incomplete":true})));
    assert!(r.observe(&json!({"githubObservedAt":15,"state":"CLOSED"})));
    r.display(&mut pr);
    assert_eq!(pr["state"], "CLOSED");
    assert!(r.predict(16., Action::Reopen));
    r.display(&mut pr);
    assert_eq!(pr["state"], "OPEN");
    assert!(r.observe(&json!({"githubObservedAt":17,"state":"MERGED"})));
    r.display(&mut pr);
    assert_eq!(pr["state"], "MERGED");
}
