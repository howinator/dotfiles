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

pub fn project(a: &V) -> Result<V> {
    let mut urls = HashMap::new();
    let mut complete = HashMap::new();
    let mut prs: Vec<V> = vec![];
    let mut stale = false;
    for task in list(&a["tasks"]) {
        let snapshot = &task["snapshot"];
        let missing = yes(&snapshot["stale"]) || yes(&snapshot["incomplete"]);
        stale |= missing;
        let stamp = snapshot["refreshed_at"].as_f64().unwrap_or(0.);
        for pr in list(&snapshot["prs"]) {
            let url = pr["url"].as_str().ok_or("Missing PR URL")?.to_lowercase();
            let idx = *urls.entry(url).or_insert_with(|| {
                prs.push(V::Null);
                prs.len() - 1
            });
            let old = &mut prs[idx];
            let mut owners = list(&old["owners"]).to_vec();
            let mut tasks = list(&old["tasks"]).to_vec();
            owners.push(task["owner"].clone());
            tasks.push(task["name"].clone());
            let missing = missing || yes(&pr["stale"]);
            stale |= missing;
            // Match codex-status.lua. A newer lookup without a head cannot
            // displace fresh evidence for a specific revision. Closed and
            // merged states resolve the PR without needing a revision.
            let identified = !missing
                && (matches!(string(&pr["state"]), "MERGED" | "CLOSED")
                    || !string(&pr["headRefOid"]).trim().is_empty());
            // Track successes too, so a later complete result clears a failure.
            if identified && pr["state"] == "OPEN" && !yes(&pr["incomplete"]) {
                let key = (idx, string(&pr["headRefOid"]));
                let latest = complete.entry(key).or_insert((stamp, pr));
                if stamp > latest.0 {
                    *latest = (stamp, pr);
                }
            }
            let rank = (pr["state"] != "?", !missing, identified, stamp);
            let previous = &old["rank"];
            if old.is_null()
                || rank
                    > (
                        yes(&previous[0]),
                        yes(&previous[1]),
                        yes(&previous[2]),
                        previous[3].as_f64().unwrap_or_default(),
                    )
            {
                *old = pr.clone();
                old["rank"] = json!(rank);
                old["stale"] = json!(missing)
            }
            old["owners"] = V::Array(owners);
            old["tasks"] = V::Array(tasks);
        }
    }
    // Resolve the revision first. A partial lookup cannot clear a confirmed
    // failure on that revision, or use an older pass to certify readiness.
    for (idx, pr) in prs.iter_mut().enumerate() {
        if pr["state"] != "OPEN" || !yes(&pr["incomplete"]) {
            continue;
        }
        let Some(&(_, prior)) = complete.get(&(idx, string(&pr["headRefOid"]))) else {
            continue;
        };
        if yes(&prior["attention"]) || prior["checksState"] == "FAILED" {
            let mut selected = prior.clone();
            selected["stale"] = json!(false);
            for field in ["owners", "tasks", "rank"] {
                selected[field] = pr[field].take();
            }
            *pr = selected;
        }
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
