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
    if partial {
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

fn snapshot(mut pr: V) -> V {
    let url = string(&pr["url"]).to_owned();
    if reviews::github::normalize_tips(&url, &mut pr).is_err() {
        pr["incomplete"] = json!(true);
        pr["headRefOid"] = V::Null;
        pr["baseRefOid"] = V::Null;
    }
    pr
}

pub fn batch(a: &V) -> Result<V> {
    let mut results = vec![];
    for (i, key) in list(&a["keys"]).iter().enumerate() {
        let alias = format!("r{i}");
        let item = &a["data"][&alias]["result"];
        let errored = list(&a["errors"]).iter().any(|e| e["path"][0] == alias);
        results.push(if !item.is_object() {
            V::Null
        } else if key[1].is_number() {
            let pr = snapshot(item.clone());
            let partial = yes(&pr["incomplete"]) || errored;
            V::Array(vec![detail(pr, partial)?])
        } else if !errored && item["nodes"].is_array() {
            V::Array(
                list(&item["nodes"])
                    .iter()
                    .filter(|v| yes(v))
                    .cloned()
                    .map(snapshot)
                    .collect(),
            )
        } else {
            V::Null
        })
    }
    Ok(V::Array(results))
}

#[derive(Clone, Copy)]
struct Observation<'a> {
    pr: &'a V,
    stale: bool,
    stamp: f64,
}

impl Observation<'_> {
    fn fresh_open(&self) -> bool {
        !self.stale && self.pr["state"] == "OPEN"
    }

    fn head(&self) -> Option<&str> {
        self.pr["headRefOid"]
            .as_str()
            .filter(|head| !head.trim().is_empty())
    }
}

fn revision_index(records: &[Observation<'_>]) -> usize {
    // A close cuts off all earlier head and CI evidence, even after a reopen.
    let mut open = records.iter().take_while(|r| r.fresh_open()).enumerate();
    let Some((idx, selected)) = open.find(|(_, r)| r.head().is_some()) else {
        return 0;
    };
    if !yes(&selected.pr["incomplete"]) {
        return idx;
    }
    // Only the newest complete result for this head can preserve an alert.
    // An older pass cannot establish readiness.
    if let Some((prior_idx, prior)) =
        open.find(|(_, r)| r.head() == selected.head() && !yes(&r.pr["incomplete"]))
    {
        if yes(&prior.pr["attention"]) || prior.pr["checksState"] == "FAILED" {
            return prior_idx;
        }
    }
    idx
}

// Match codex-status.lua. Preserve lifecycle and metadata from the newest
// reliable observation, including draft transitions without a head SHA.
fn project_row(records: &mut [Observation<'_>]) -> V {
    records.sort_by(|a, b| {
        (a.pr["state"] == "?", a.stale)
            .cmp(&(b.pr["state"] == "?", b.stale))
            .then_with(|| b.stamp.total_cmp(&a.stamp))
    });
    let latest = records[0];
    let idx = revision_index(records);
    let mut pr = latest.pr.clone();
    pr["stale"] = json!(latest.stale);
    if idx > 0 {
        let evidence = records[idx].pr;
        // Never attach the newer headless timestamp to an older revision.
        for key in [
            "headRefOid",
            "githubObservedAt",
            "incomplete",
            "checksState",
            "ci",
            "review",
            "reviewDecision",
            "reviewPending",
            "attention",
            "mergeStateStatus",
            "mergeable",
        ] {
            pr[key] = evidence[key].clone();
        }
        let lifecycle = &records[..=idx];
        if let Some(draft) = lifecycle.iter().find_map(|r| r.pr["isDraft"].as_bool()) {
            pr["isDraft"] = json!(draft);
        }
        // A pass from before a draft transition cannot certify publication.
        if lifecycle.iter().any(|r| yes(&r.pr["isDraft"]))
            && !yes(&pr["isDraft"])
            && !yes(&pr["attention"])
            && pr["checksState"] != "FAILED"
        {
            pr["incomplete"] = json!(true);
        }
        let status = pulls::status(&pr, latest.stale);
        pr["status"] = json!(status);
        pr["readyToMerge"] = json!(status == pulls::PrStatus::Ready);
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
            group.records.push(Observation {
                pr,
                stale: missing,
                stamp,
            });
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
            assert_eq!(pr["headRefOid"], "a");
            assert_eq!(pr["githubObservedAt"], 10);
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
            assert!(!reviews::merge_attempts(&history, pr, false).is_empty());
        }
        for state in ["CLOSED", "MERGED"] {
            let mut final_record = closed.clone();
            final_record["snapshot"]["refreshed_at"] = json!(40);
            final_record["snapshot"]["prs"][0]["state"] = json!(state);
            let result = project(&json!({"tasks":[reopened,final_record]})).unwrap();
            let pr = &result["prs"][0];
            assert_eq!(pr["state"], state);
            assert!(reviews::merge_attempts(&history, pr, false).is_empty());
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
