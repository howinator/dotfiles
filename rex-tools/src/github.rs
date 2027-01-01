//! The transport owns gh, rate-limit pauses and the shared cache lock.
//! Rust maps keyed queries to aliases and keeps partial evidence conservative.
use super::*;
use std::collections::HashMap;

pub fn query(a: &V) -> Result<V> {
    let mut fields = vec![];
    for (i, key) in list(&a["keys"]).iter().enumerate() {
        let (owner, name) = string(&key[0])
            .split_once('/')
            .ok_or("Invalid repository")?;
        let reference = &key[1];
        let selection = if reference.is_u64() {
            format!(
                "pullRequest(number:{reference}) {{ {} }}",
                string(&a["details"])
            )
        } else {
            if !reference.is_string() {
                return Err("Invalid branch".into());
            }
            format!("pullRequests(first:30,headRefName:{reference},orderBy:{{field:CREATED_AT,direction:DESC}}) {{ nodes {{ {} }} }}",string(&a["basic"]))
        };
        fields.push(format!(
            "r{i}:repository(owner:{},name:{}) {{ result:{selection} }}",
            json!(owner),
            json!(name)
        ));
    }
    Ok(json!(format!(
        "query {{ rateLimit {{ cost remaining resetAt }} {} }}",
        fields.join(" ")
    )))
}

fn detail(mut pr: V, partial: bool) -> Result<V> {
    let obj = pr.as_object_mut().ok_or("Invalid GitHub response")?;
    pr_field(obj, "latestReviews", "nodes");
    pr_field(obj, "reviewRequests", "totalCount");
    let commits = obj.shift_remove("commits").unwrap_or_default();
    if let Some(last) = list(&commits["nodes"]).first() {
        let ctx = &last["commit"]["statusCheckRollup"]["contexts"];
        let mut checks = list(&ctx["nodes"]).to_vec();
        if ctx["totalCount"].as_u64().unwrap_or_default() > checks.len() as u64 {
            checks.push(json!({}));
        }
        pr["statusCheckRollup"] = V::Array(checks)
    }
    let mut result = pulls::summarize(pr)?;
    if partial
        || (result["state"] == "OPEN"
            && (!result["isDraft"].is_boolean() || string(&result["mergeStateStatus"]).is_empty()))
    {
        result["incomplete"] = json!(true);
        result["readyToMerge"] = json!(false);
        if result["ci"] == "No checks" {
            result["ci"] = json!("CI ?")
        }
    }
    Ok(result)
}

fn pr_field(obj: &mut serde_json::Map<String, V>, key: &str, field: &str) {
    let value = obj
        .get(key)
        .and_then(|v| v.get(field))
        .cloned()
        .unwrap_or_default();
    obj.insert(key.into(), value);
}

#[derive(serde::Serialize, serde::Deserialize)]
enum RevisionEvidence {
    Verified,
    Unavailable,
    Contradictory,
}

const REVISION_FIELDS: [&str; 3] = ["headRefOid", "baseRefOid", "baseRefName"];

fn compatible_revision(branch: &V, detail: &V) -> bool {
    // Legacy rows have no verdict. Require positive agreement even then.
    let verified = |pr: &V| match pr.get("rexRevision") {
        None => true,
        Some(value) => match serde_json::from_value(value.clone()) {
            Ok(RevisionEvidence::Verified) => true,
            Ok(RevisionEvidence::Contradictory | RevisionEvidence::Unavailable) | Err(_) => false,
        },
    };
    verified(branch)
        && verified(detail)
        && REVISION_FIELDS
            .iter()
            .all(|key| !string(&branch[*key]).trim().is_empty() && branch[*key] == detail[*key])
}

fn snapshot(mut pr: V) -> V {
    let url = string(&pr["url"]).to_owned();
    if reviews::github::normalize_tips(&url, &mut pr).is_err() {
        let live = string(&pr["headRef"]["target"]["oid"]);
        let evidence = if reviews::github::oid(live)
            && reviews::github::oid(string(&pr["headRefOid"]))
            && live != pr["headRefOid"]
        {
            RevisionEvidence::Contradictory
        } else {
            RevisionEvidence::Unavailable
        };
        pr["rexRevision"] = json!(evidence);
        pr["incomplete"] = json!(true);
        pr["headRefOid"] = V::Null;
        pr["baseRefOid"] = V::Null;
    } else if pr["state"] == "OPEN"
        && REVISION_FIELDS
            .iter()
            .all(|key| !string(&pr[*key]).trim().is_empty())
    {
        pr["rexRevision"] = json!(RevisionEvidence::Verified);
    }
    pr
}

pub fn batch(a: &V) -> Result<V> {
    let mut results = vec![];
    for (i, key) in list(&a["keys"]).iter().enumerate() {
        let alias = format!("r{i}");
        let item = &a["data"][&alias]["result"];
        let mut errors = list(&a["errors"]).iter().filter(|e| e["path"][0] == alias);
        results.push(if !item.is_object() {
            V::Null
        } else if key[1].is_number() {
            let pr = snapshot(item.clone());
            let partial = yes(&pr["incomplete"]) || errors.next().is_some();
            V::Array(vec![detail(pr, partial)?])
        } else if item["nodes"].is_array()
            && !errors
                .clone()
                .any(|e| e["path"][2] != "nodes" || !e["path"][3].is_u64())
        {
            V::Array(
                list(&item["nodes"])
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| yes(v))
                    .map(|(index, node)| {
                        let mut pr = snapshot(node.clone());
                        if errors.clone().any(|e| {
                            let path = &e["path"];
                            path[2] != "nodes" || path[3].as_u64().is_none_or(|i| i == index as u64)
                        }) {
                            pr["incomplete"] = json!(true);
                        }
                        pr
                    })
                    .collect(),
            )
        } else {
            V::Null
        })
    }
    Ok(V::Array(results))
}

pub fn lookup_at(pr: &V) -> Option<f64> {
    pr["githubObservedAt"]
        .as_f64()
        .or_else(|| pr["githubLookupAt"].as_f64())
}

#[derive(Clone, Copy)]
struct Observation<'a> {
    pr: &'a V,
    stale: bool,
    stamp: f64,
    retained: bool,
}

impl<'a> Observation<'a> {
    fn new(pr: &'a V, stale: bool, stamp: f64) -> Self {
        Self {
            pr,
            stale: stale || yes(&pr["stale"]),
            retained: false,
            stamp: lookup_at(pr).unwrap_or(stamp),
        }
    }

    fn retained(pr: &'a V, owner_stamp: f64) -> Self {
        let mut record = Self::new(pr, false, 0.);
        record.retained = true;
        record.stamp = record.stamp.min(owner_stamp);
        record
    }

    fn fresh_open(&self) -> bool {
        !self.stale && self.pr["state"] == "OPEN"
    }

    // Draft status belongs to the PR, independent of the observed head.
    fn draft(&self) -> Option<(f64, bool)> {
        let at = self.pr["rexDraftAt"].as_f64().unwrap_or(self.stamp);
        Some((at, self.pr["isDraft"].as_bool()?))
    }

    fn head(&self) -> Option<&'a str> {
        self.pr["headRefOid"]
            .as_str()
            .filter(|head| !head.trim().is_empty())
    }
}

// Both publication and project aggregation walk newest first. Missing
// SHAs provide no revision evidence. A different known SHA ends this
// run, even if an older observation has the same SHA again.
fn revision_history<'a>(
    older: impl Iterator<Item = Observation<'a>>,
) -> impl Iterator<Item = (Observation<'a>, &'a str)> {
    older
        .take_while(Observation::fresh_open)
        .filter_map(|row| row.head().map(|sha| (row, sha)))
}

// Keep the detail clock intact for revision comparison.
// A sibling may know about a close between these two observations.
pub fn with_discovery(detail: &V, discovery: V) -> V {
    let mut row = project_row(&mut [
        Observation::new(detail, false, 0.),
        Observation::new(&discovery, false, 0.),
    ]);
    if !yes(&row["rexDiscovery"]) {
        row["rexBranch"] = discovery;
    }
    row
}

// Older snapshots could retain an OPEN detail dated at the last close.
// Reconstruct the lifecycle without carrying its expired checks or draft.
pub fn expire_closed_detail(pr: &mut V) -> bool {
    let Some(at) = pr["rexClosedAt"].as_f64() else {
        return false;
    };
    if pr["state"] != "OPEN" || lookup_at(pr).is_none_or(|t| t > at) {
        return false;
    }
    let stale = yes(&pr["stale"]);
    let branch = &pr["rexBranch"];
    *pr = if yes(&branch["rexDiscovery"]) && lookup_at(branch).is_some_and(|t| t > at) {
        let mut reopened = branch.clone();
        reopened["rexClosedAt"] = json!(at);
        reopened
    } else {
        json!({"state":"CLOSED","url":pr["url"],"number":pr["number"],"title":pr["title"],
               "createdAt":pr["createdAt"],"githubLookupAt":at})
    };
    if stale {
        pr["stale"] = json!(true);
    }
    true
}

// Keep the last close across publications, even when a complete reopen
// replaces all revision evidence. Other owners may still hold older rows.
pub fn publish(current: &V, previous: Option<&V>, refreshed: f64) -> V {
    let Some(old) = previous else {
        return current.clone();
    };
    // Apply the same source ordering as sibling aggregation before replacing
    // a snapshot. A URL-only poll can replay either side of a transition.
    // Undated legacy rows still provide history, never outrank a fresh poll.
    let mut records = Vec::with_capacity(4);
    add_observation(&mut records, Observation::new(current, false, refreshed));
    let prior = Observation::new(old, false, refreshed);
    if lookup_at(current).is_some() && lookup_at(old).is_some() {
        add_observation(&mut records, prior);
        order_observations(&mut records);
    }
    let selected = records[0].pr;
    if selected["state"] != "OPEN" {
        return selected.clone();
    }
    let cutoff = close_cutoff(&records)
        .into_iter()
        .chain(close_cutoff(&[prior]))
        .reduce(f64::max);
    let mut row = selected.clone();
    if !yes(&selected["rexDiscovery"]) {
        if let Some(discovery) = records
            .iter()
            .find(|r| r.fresh_open() && yes(&r.pr["rexDiscovery"]) && r.stamp > records[0].stamp)
        {
            row = with_discovery(selected, discovery.pr.clone());
        }
    }
    if let Some(at) = cutoff {
        if row["rexDraftAt"].as_f64().is_some_and(|t| t <= at) {
            crate::support::remove(&mut row, "isDraft");
            crate::support::remove(&mut row, "rexDraftAt");
        }
        row["rexClosedAt"] = json!(at);
        if expire_closed_detail(&mut row) || prior.stamp <= at {
            return row;
        }
    }
    if prior.fresh_open() && yes(&row["incomplete"]) {
        if let Some((at, draft)) = prior.draft() {
            if cutoff.is_none_or(|t| at > t)
                && Observation::new(&row, false, refreshed)
                    .draft()
                    .is_none_or(|(t, _)| at > t)
            {
                row["isDraft"] = json!(draft);
                row["rexDraftAt"] = json!(at);
            }
        }
        // When a replay leaves the previous detail current, only its history
        // is older. Recheck that history against any newly observed close.
        let older = (selected != old)
            .then_some(old)
            .into_iter()
            .chain(list(&old["rexEvidence"]));
        return retain_evidence(&row, older, refreshed);
    }
    row
}

// Retain only the most recent source for each signal on this revision.
// Repeated partial responses must not grow a nested snapshot history.
// Keep original observation times so a sibling's newer complete lookup
// can supersede these sources when the project view combines owners.
fn retain_evidence<'a>(current: &V, older: impl Iterator<Item = &'a V>, refreshed: f64) -> V {
    let latest = Observation::new(current, false, refreshed);
    let mut retained = Vec::new();
    let mut seen = [false; 7];
    let cutoff = current["rexClosedAt"].as_f64();
    let older = older
        .map(|source| Observation::new(source, false, refreshed))
        .take_while(|r| cutoff.is_none_or(|at| r.stamp > at));
    let mut head = latest.head();
    for (record, sha) in revision_history(older) {
        if *head.get_or_insert(sha) != sha {
            // A sibling may still hold an older snapshot of the returning
            // SHA. Preserve the boundary, never the other revision's alerts.
            retained.push(json!({"state":"OPEN","headRefOid":sha,
                "githubLookupAt":record.stamp,"incomplete":true}));
            break;
        }
        let source = record.pr;
        let complete = !yes(&source["incomplete"]);
        let signals = [
            true,
            source["checksState"] == "FAILED",
            pulls::changes_requested(source),
            pulls::review_requested(source),
            pulls::base_update(source).is_some(),
            source["mergeable"] == "CONFLICTING" || source["mergeStateStatus"] == "DIRTY",
            yes(&source["attention"]),
        ];
        let mut keep = complete;
        for (prior, signal) in seen.iter_mut().zip(signals) {
            keep |= signal && !*prior;
            *prior |= signal;
        }
        if keep {
            // Keep alert history separate from the daemon’s merge checks.
            let mut row = json!({"state":"OPEN","headRefOid":sha,"githubLookupAt":record.stamp});
            for key in [
                "incomplete",
                "checksState",
                "ci",
                "reviewDecision",
                "review",
                "reviewPending",
                "mergeable",
                "mergeStateStatus",
                "attention",
            ] {
                if let Some(value) = source.get(key) {
                    row[key] = value.clone();
                }
            }
            retained.push(row);
        }
        if complete {
            break;
        }
    }
    if retained.is_empty() && !current["rexEvidence"].is_array() {
        return current.clone();
    }
    let mut records = vec![latest];
    records.extend(
        retained
            .iter()
            .map(|p| Observation::retained(p, latest.stamp)),
    );
    let mut row = reduce(&records);
    if retained.is_empty() {
        crate::support::remove(&mut row, "rexEvidence");
    } else {
        row["rexEvidence"] = V::Array(retained);
    }
    row
}

// Keep the current revision and lifecycle intact. Historical evidence may
// supply alerts, never certify readiness or settle a merge attempt.
fn project_row(records: &mut [Observation<'_>]) -> V {
    order_observations(records);
    reduce(records)
}

fn add_observation<'a>(records: &mut Vec<Observation<'a>>, row: Observation<'a>) {
    records.push(row);
    if row.fresh_open() && yes(&row.pr["rexBranch"]["rexDiscovery"]) {
        records.push(Observation::new(&row.pr["rexBranch"], false, row.stamp));
    }
}

// Branch and detail aliases in one request share a timestamp. A close
// expires that entire instant, including details listed before it.
fn lifecycle_order(pr: &V) -> u8 {
    match string(&pr["state"]) {
        "MERGED" => 0,
        "CLOSED" => 1,
        _ => 2,
    }
}

fn order_observations(records: &mut [Observation<'_>]) {
    records.sort_by(|a, b| {
        (a.pr["state"] == "?", a.stale)
            .cmp(&(b.pr["state"] == "?", b.stale))
            .then_with(|| b.stamp.total_cmp(&a.stamp))
            .then_with(|| lifecycle_order(a.pr).cmp(&lifecycle_order(b.pr)))
    });
    // Choose the detail independently of owner order. Discoveries from
    // its own request can veto readiness just like newer branch lookups.
    if !records[0].fresh_open() {
        return;
    }
    let cutoff = close_cutoff(records);
    let Some(i) = records.iter().position(|r| {
        r.fresh_open()
            && !r.retained
            && !yes(&r.pr["rexDiscovery"])
            && cutoff.is_none_or(|at| r.stamp > at)
    }) else {
        return;
    };
    let detail = records[i];
    let conflict = records.iter().position(|r| {
        r.fresh_open()
            && yes(&r.pr["rexDiscovery"])
            && (r.stamp > detail.stamp
                || (r.stamp == detail.stamp && !yes(&detail.pr["incomplete"])))
            && !compatible_revision(r.pr, detail.pr)
    });
    // An equally dated partial detail already withholds readiness and
    // may carry an independent failure that discovery cannot describe.
    let winner = match conflict {
        Some(j) if records[j].stamp == records[0].stamp => j,
        Some(_) => 0,
        None => i,
    };
    records[..=winner].rotate_right(1);
}

fn close_cutoff(records: &[Observation<'_>]) -> Option<f64> {
    records
        .iter()
        .flat_map(|r| {
            [
                r.pr["rexClosedAt"].as_f64(),
                (!r.stale && matches!(string(&r.pr["state"]), "CLOSED" | "MERGED"))
                    .then_some(r.stamp),
            ]
        })
        .flatten()
        .reduce(f64::max)
}

fn reduce(records: &[Observation<'_>]) -> V {
    let latest = records[0];
    let mut pr = latest.pr.clone();
    crate::support::remove(&mut pr, "rexLastComplete");
    pr["stale"] = json!(latest.stale);
    if latest.fresh_open() {
        // Only fresh rows can rebuild history. A failed lookup leaves the
        // cached findings head intact, without supplying merge evidence.
        crate::support::remove(&mut pr, "rexPriorAlerts");
        // A close cuts off earlier evidence even if the PR later reopens.
        let cutoff = close_cutoff(records);
        let open = records
            .iter()
            .take_while(|r| r.fresh_open() && cutoff.is_none_or(|at| r.stamp > at));
        // A late publication can carry an older draft observation. Compare
        // the source times, keeping the first owner on an exact tie.
        crate::support::remove(&mut pr, "isDraft");
        crate::support::remove(&mut pr, "rexDraftAt");
        let mut newest = cutoff;
        for (at, draft) in open.clone().filter_map(Observation::draft) {
            if newest.is_none_or(|prior| at > prior) {
                pr["isDraft"] = json!(draft);
                pr["rexDraftAt"] = json!(at);
                newest = Some(at);
            }
        }
        if !yes(&pr["incomplete"]) {
            if pr["isDraft"] != latest.pr["isDraft"] {
                let status = pulls::status(&pr, false);
                pr["status"] = json!(status);
                pr["readyToMerge"] = json!(status == pulls::PrStatus::Ready);
            }
            return pr;
        }
        if let Some(head) = open.clone().find_map(|r| r.head()) {
            let history = || {
                revision_history(open.clone().skip(1).copied())
                    .take_while(|(_, sha)| *sha == head)
                    .map(|(record, _)| record)
            };
            let mut alerts = json!({"headRefOid":head});
            for record in history() {
                let prior = record.pr;
                if prior["checksState"] == "FAILED" && alerts["checksState"].is_null() {
                    alerts["checksState"] = json!("FAILED");
                    alerts["ci"] = prior["ci"].clone();
                }
                if pulls::changes_requested(prior) && alerts["reviewDecision"].is_null() {
                    alerts["reviewDecision"] = json!("CHANGES_REQUESTED");
                    alerts["review"] = prior["review"].clone();
                }
                if pulls::review_requested(prior) {
                    alerts["reviewPending"] = json!(true);
                    if alerts["review"].is_null() {
                        alerts["review"] = prior["review"].clone();
                    }
                }
                if alerts["mergeStateStatus"].is_null() && pulls::base_update(prior).is_some() {
                    alerts["mergeStateStatus"] = prior["mergeStateStatus"].clone();
                }
                if prior["mergeable"] == "CONFLICTING" || prior["mergeStateStatus"] == "DIRTY" {
                    alerts["mergeable"] = json!("CONFLICTING");
                }
                if yes(&prior["attention"]) {
                    alerts["attention"] = json!(true);
                }
                if !yes(&prior["incomplete"]) {
                    break;
                }
            }
            pr["rexPriorAlerts"] = alerts;
        }
        pr["status"] = json!(pulls::status(&pr, false));
        pr["readyToMerge"] = json!(false);
    }
    pr
}

#[derive(Default)]
struct SharedPr<'a> {
    records: Vec<Observation<'a>>,
    owners: Vec<&'a V>,
    tasks: Vec<&'a V>,
}

pub fn project(a: &V) -> Result<V> {
    let mut urls = HashMap::new();
    let mut groups = Vec::new();
    let mut stale = false;
    for task in list(&a["tasks"]) {
        let snapshot = &task["snapshot"];
        let missing = yes(&snapshot["stale"]) || yes(&snapshot["incomplete"]);
        stale |= missing;
        let stamp = snapshot["refreshed_at"].as_f64().unwrap_or(0.);
        for pr in list(&snapshot["prs"]) {
            let url = pr["url"].as_str().ok_or("Missing PR URL")?.to_lowercase();
            let idx = *urls.entry(url).or_insert_with(|| {
                groups.push(SharedPr::default());
                groups.len() - 1
            });
            let group = &mut groups[idx];
            group.owners.push(&task["owner"]);
            group.tasks.push(&task["name"]);
            let missing = missing || yes(&pr["stale"]);
            stale |= missing;
            let current = Observation::new(pr, missing, stamp);
            add_observation(&mut group.records, current);
            if current.fresh_open() && yes(&pr["incomplete"]) {
                for prior in list(&pr["rexEvidence"]) {
                    group
                        .records
                        .push(Observation::retained(prior, current.stamp));
                }
            }
        }
    }
    let mut prs = Vec::with_capacity(groups.len());
    for mut group in groups {
        let mut pr = project_row(&mut group.records);
        pr["owners"] = json!(group.owners);
        pr["tasks"] = json!(group.tasks);
        prs.push(pr);
    }
    let closed = |p: &V| matches!(string(&p["state"]), "MERGED" | "CLOSED");
    prs.sort_by(|a, b| {
        closed(a)
            .cmp(&closed(b))
            .then_with(|| string(&b["createdAt"]).cmp(string(&a["createdAt"])))
    });
    Ok(json!({"prs":prs,"stale":stale}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_alias_does_not_certify_clean_pr() {
        let item = json!({"state":"OPEN","mergeable":"MERGEABLE","mergeStateStatus":"CLEAN",
            "isDraft":false,"reviewRequests":{"totalCount":0},"latestReviews":{"nodes":[]},
            "commits":{"nodes":[{"commit":{"statusCheckRollup":null}}]}});
        let evidence = json!({"keys":[["org/repo",1],["org/repo",2]],"data":{"r0":{"result":item},"r1":{"result":item}},
            "errors":[{"path":["r1","result","commits"]}]});
        let result = batch(&evidence).unwrap();
        assert_eq!(result[0][0]["readyToMerge"], true);
        assert_eq!(result[1][0]["readyToMerge"], false);
        assert_eq!(result[1][0]["ci"], "CI ?");
    }

    #[test]
    fn draft_and_publication_keep_lifecycle_separate_from_head_evidence() {
        let green = json!({"snapshot":{"refreshed_at":10,"prs":[{"url":"pr","state":"OPEN",
            "title":"old","headRefOid":"a","githubObservedAt":10,"isDraft":false,
            "checksState":"PASSED","reviewPending":false,"mergeStateStatus":"CLEAN","mergeable":"MERGEABLE"}]}});
        let draft = json!({"snapshot":{"refreshed_at":20,"prs":[{"url":"pr","state":"OPEN",
            "title":"new","incomplete":true,"isDraft":true,"githubObservedAt":20}]}});
        for tasks in [json!([green, draft]), json!([draft, green])] {
            let view = project(&json!({"tasks":tasks})).unwrap();
            let pr = &view["prs"][0];
            assert_eq!(pr["title"], "new");
            assert!(pr["headRefOid"].is_null());
            assert_eq!(pr["githubObservedAt"], 20);
            assert_eq!(pr["readyToMerge"], false);
            assert_eq!(priority::pull(pr, false).hint, "Draft");
        }
        let published = json!({"snapshot":{"refreshed_at":30,"prs":[{"url":"pr","state":"OPEN",
            "incomplete":true,"isDraft":false}]}});
        let view = project(&json!({"tasks":[draft,green,published]})).unwrap();
        let pr = &view["prs"][0];
        assert_eq!(pr["isDraft"], false);
        assert_eq!(priority::pull(pr, false).hint, "Refresh PR");
    }

    #[test]
    fn shared_owner_sequences_also_hold_across_successive_publications() {
        let cases: V =
            serde_json::from_str(include_str!("../../tests/rex-pr-evidence.json")).unwrap();
        for case in list(&cases) {
            let mut snapshot = json!({});
            let mut sibling = json!({});
            let mut rest = json!({});
            for (index, row) in list(&case["rows"]).iter().enumerate() {
                let mut pr = json!({"url":"pr","state":"OPEN","isDraft":false,
                    "mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","reviewPending":false});
                if row[2] != "-" {
                    pr["headRefOid"] = row[2].clone();
                }
                if row[1] == 0 {
                    pr["incomplete"] = json!(true);
                    pr["githubLookupAt"] = row[0].clone();
                } else {
                    pr["githubObservedAt"] = row[1].clone();
                }
                match string(&row[3]) {
                    "fail" => pr["checksState"] = json!("FAILED"),
                    "pass" => pr["checksState"] = json!("PASSED"),
                    "conflict" => pr["mergeable"] = json!("CONFLICTING"),
                    "review" => pr["reviewDecision"] = json!("REVIEW_REQUIRED"),
                    "changes" => pr["reviewDecision"] = json!("CHANGES_REQUESTED"),
                    "missing" => (),
                    other => panic!("Unknown fixture signal {other}"),
                }
                let refresh = |before: &V| {
                    pulls::snapshot(&json!({"previous":before["prs"],
                        "known":{"pr":pr},"tracked":["pr"],"now":row[0],"refreshed":before["refreshed_at"]}))
                        .unwrap()["snapshot"].take()
                };
                snapshot = refresh(&snapshot);
                if index == 0 {
                    sibling = snapshot.clone();
                } else {
                    rest = refresh(&rest);
                }
            }
            let mut history = json!({});
            if case["attempt"].is_number() {
                history = json!({"reviews":{"job":{"url":"pr","state":"Verify merge",
                    "head":"a","activity_at":case["attempt"]}}});
            }
            let mixed =
                project(&json!({"tasks":[{"snapshot":sibling},{"snapshot":rest}]})).unwrap();
            for data in [snapshot, mixed] {
                let view = pr_cache::with_reviews(data, &history);
                assert_eq!(
                    priority::pull(&view["prs"][0], false).hint,
                    case["action"],
                    "{case}"
                );
            }
        }
    }

    #[test]
    fn partial_publications_keep_bounded_evidence_with_original_times() {
        let mut row = json!({"url":"pr","state":"OPEN","headRefOid":"a",
            "githubObservedAt":10,"reviewDecision":"CHANGES_REQUESTED"});
        for at in 11..100 {
            let mut next = json!({"url":"pr","state":"OPEN","headRefOid":"a",
                "githubLookupAt":at,"incomplete":true});
            if at == 12 {
                next["checksState"] = json!("FAILED");
            }
            row = publish(&next, Some(&row), 0.);
        }
        assert_eq!(list(&row["rexEvidence"]).len(), 3);
        assert!(list(&row["rexEvidence"])
            .iter()
            .all(|p| p["rexEvidence"].is_null()));
        assert_eq!(row["rexEvidence"][2]["githubLookupAt"].as_f64(), Some(10.));
        assert!(row["rexLastComplete"].is_null());
        assert_eq!(priority::pull(&row, false).hint, "Fix CI");
        for (at, hint) in [(11, "Fix CI"), (13, "Refresh PR")] {
            let other = json!({"url":"pr","state":"OPEN","headRefOid":"a",
                "githubObservedAt":at,"checksState":"PASSED"});
            let view = project(&json!({"tasks":[{"snapshot":{"prs":[row]}},
                {"snapshot":{"prs":[other]}}]}))
            .unwrap();
            let pr = &view["prs"][0];
            assert_eq!(priority::pull(pr, false).hint, hint);
            assert!(!pulls::alerts(pr).changes);
            assert_eq!(pr["readyToMerge"], false);
        }
        let closed = publish(&json!({"state":"CLOSED"}), Some(&row), 0.);
        let reopened = publish(
            &json!({"state":"OPEN","incomplete":true}),
            Some(&closed),
            0.,
        );
        assert!(reopened["rexEvidence"].is_null());
        assert_eq!(priority::pull(&reopened, false).hint, "Refresh PR");
    }

    #[test]
    fn historical_checks_do_not_supply_the_current_revision() {
        let green = json!({"snapshot":{"refreshed_at":20,"prs":[{"url":"pr","state":"OPEN",
            "headRefOid":"b","githubObservedAt":20,"isDraft":false,"checksState":"PASSED",
            "reviewPending":false,"mergeStateStatus":"CLEAN","mergeable":"MERGEABLE"}]}});
        let partial = json!({"snapshot":{"refreshed_at":30,"prs":[{"url":"pr","state":"OPEN",
            "githubObservedAt":30,"isDraft":false,"incomplete":true}]}});
        for tasks in [json!([green, partial]), json!([partial, green])] {
            let data = project(&json!({"tasks":tasks})).unwrap();
            let pr = &data["prs"][0];
            assert_eq!(priority::pull(pr, false).hint, "Refresh PR");
            assert_eq!(pr["readyToMerge"], false);
            assert!(pr["headRefOid"].is_null());
            let history = json!({"reviews":{
                "old":{"url":"pr","head":"a","state":"Verify merge","activity_at":15},
                "same":{"url":"pr","head":"b","state":"Verify merge","activity_at":18},
                "new":{"url":"pr","head":"a","state":"Verify merge","activity_at":25}
            }});
            assert_eq!(
                reviews::uncertain_submission(&history, pr),
                Some(&history["reviews"]["new"])
            );
            let findings = json!({"reviews":{
                "fix":{"url":"pr","head":"b","state":"Changes requested"},
                "later":{"url":"pr","head":"b","state":"Reviewing"}
            }});
            let view = pr_cache::with_reviews(data, &findings);
            assert_eq!(priority::pull(&view["prs"][0], false).hint, "Revise PR");
            assert!(!yes(&view["prs"][0]["rexReview"]));
        }
    }

    #[test]
    fn reopen_does_not_inherit_a_head_from_before_the_close() {
        let history = json!({"reviews":{"job":{"url":"pr","head":"a","state":"Verify merge"}}});
        let earlier = json!({"snapshot":{"refreshed_at":10,"prs":[
            {"url":"pr","state":"OPEN","headRefOid":"b","checksState":"FAILED"}]}});
        let closed = json!({"snapshot":{"refreshed_at":20,"prs":[
            {"url":"pr","state":"CLOSED","headRefOid":"a"}]}});
        let reopened = json!({"snapshot":{"refreshed_at":30,"prs":[
            {"url":"pr","state":"OPEN","incomplete":true}]}});
        for tasks in [
            json!([closed, reopened]),
            json!([reopened, closed]),
            json!([earlier, reopened, closed]),
            json!([closed, reopened, earlier]),
        ] {
            let result = project(&json!({"tasks":tasks})).unwrap();
            let pr = &result["prs"][0];
            assert_eq!(pr["state"], "OPEN");
            assert!(pr["headRefOid"].is_null());
            assert!(reviews::uncertain_submission(&history, pr).is_some());
        }
        for state in ["CLOSED", "MERGED"] {
            let mut final_record = closed.clone();
            final_record["snapshot"]["refreshed_at"] = json!(40);
            final_record["snapshot"]["prs"][0]["state"] = json!(state);
            let result = project(&json!({"tasks":[reopened,final_record]})).unwrap();
            let pr = &result["prs"][0];
            assert_eq!(pr["state"], state);
            assert!(reviews::uncertain_submission(&history, pr).is_none());
        }
    }

    #[test]
    fn partial_refresh_uses_only_the_latest_complete_result_for_the_head() {
        let owner = |name: &str, time: u64, state: &str, partial: bool| {
            json!({"name":name,"owner":name,"snapshot":{"refreshed_at":time,"prs":[{
                "state":"OPEN","url":"pr","headRefOid":"b","incomplete":partial,
                "checksState":state,"attention":state=="FAILED"
            }]}})
        };
        let mut input = json!({"tasks":[
            owner("partial", 30, "UNKNOWN", true),
            owner("passed", 20, "PASSED", false),
            owner("failed", 10, "FAILED", false)
        ]});
        let result = project(&input).unwrap();
        assert_eq!(priority::pull(&result["prs"][0], false).hint, "Refresh PR");
        input["tasks"][2]["snapshot"]["refreshed_at"] = json!(25);
        let result = project(&input).unwrap();
        let pr = &result["prs"][0];
        assert_eq!(priority::pull(pr, false).hint, "Fix CI");
        assert_eq!(pr["owners"], json!(["partial", "passed", "failed"]));
        assert_eq!(pr["tasks"], pr["owners"]);
    }

    #[test]
    fn preserve_all_owners_and_use_fresh_evidence() {
        let a = json!({"tasks":[
            {"name":"a","owner":"Alice","snapshot":{"stale":true,"refreshed_at":9,"prs":[{"state":"CLOSED","url":"URL"}]}},
            {"name":"b","owner":"Bob","snapshot":{"stale":false,"refreshed_at":1,"prs":[{"state":"OPEN","url":"url"}]}}
        ]});
        let result = project(&a).unwrap();
        assert_eq!(result["stale"], true);
        let pr = &result["prs"][0];
        assert_eq!(pr["state"], "OPEN");
        assert_eq!(pr["tasks"], json!(["a", "b"]));
        assert_eq!(pr["owners"], json!(["Alice", "Bob"]));
    }
}
