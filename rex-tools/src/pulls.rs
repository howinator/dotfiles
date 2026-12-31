use super::*;

pub fn status(p: &V, stale: bool) -> &'static str {
    match evidence(p, stale) {
        "calculating" => "blocked",
        other => other,
    }
}

pub fn evidence(p: &V, stale: bool) -> &'static str {
    if stale || yes(&p["stale"]) || yes(&p["incomplete"]) {
        return "unknown";
    }
    match string(&p["state"]) {
        "CLOSED" => return "closed",
        "MERGED" => return "merged",
        "OPEN" => {}
        _ => return "unknown",
    }
    if yes(&p["isDraft"]) {
        return "draft";
    }
    let merge = string(&p["mergeStateStatus"]);
    let possible = string(&p["mergeable"]);
    if yes(&p["attention"])
        || possible == "CONFLICTING"
        || matches!(
            merge,
            "BLOCKED" | "BEHIND" | "DIRTY" | "UNSTABLE" | "HAS_HOOKS"
        )
        || matches!(
            string(&p["reviewDecision"]),
            "CHANGES_REQUESTED" | "REVIEW_REQUIRED"
        )
        || yes(&p["reviewPending"])
        || matches!(string(&p["checksState"]), "FAILED" | "PENDING")
    {
        return "blocked";
    }
    if p["checksState"] == "PASSED" && p["reviewPending"] == false && p["isDraft"] == false {
        if merge == "CLEAN" && possible == "MERGEABLE" {
            return "ready";
        }
        if !merge.is_empty() && !possible.is_empty() && [merge, possible].contains(&"UNKNOWN") {
            return "calculating";
        }
    }
    "unknown"
}

pub fn aggregate(prs: &[V], stale: bool) -> &'static str {
    let states: Vec<_> = prs.iter().map(|p| status(p, stale)).collect();
    for s in ["unknown", "blocked", "draft", "ready"] {
        if states.contains(&s) {
            return s;
        }
    }
    if !states.is_empty() && states.iter().all(|s| *s == "merged") {
        "merged"
    } else {
        "unknown"
    }
}

pub(super) fn summarize(mut p: V) -> Result<V> {
    let obj = p.as_object_mut().ok_or("Invalid pull request")?;
    let checks = obj.remove("statusCheckRollup").unwrap_or_default();
    let reviews = obj.remove("latestReviews").unwrap_or_default();
    let requests = obj.remove("reviewRequests").unwrap_or_default();
    if p["state"] != "OPEN" {
        return Ok(p);
    }
    let (mut failed, mut pending, mut passed) = (0, 0, 0);
    let total = list(&checks).len();
    for check in list(&checks) {
        let state = ["conclusion", "state", "status"]
            .iter()
            .map(|k| string(&check[*k]))
            .find(|s| !s.is_empty())
            .unwrap_or("");
        match state.to_uppercase().as_str() {
            "FAILURE" | "ERROR" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED"
            | "STARTUP_FAILURE" | "STALE" => failed += 1,
            "SUCCESS" => passed += 1,
            "NEUTRAL" | "SKIPPED" => {}
            _ => pending += 1,
        }
    }
    let (ci, state) = if failed > 0 {
        (format!("CI failed {failed}/{total}"), "FAILED")
    } else if pending > 0 {
        (format!("CI pending {}/{total}", total - pending), "PENDING")
    } else if passed > 0 {
        (format!("CI passed {passed}/{total}"), "PASSED")
    } else if total > 0 {
        ("CI skipped".into(), "PASSED")
    } else if checks.is_null() {
        ("CI ?".into(), "UNKNOWN")
    } else {
        ("No checks".into(), "PASSED")
    };
    let decision = string(&p["reviewDecision"]);
    let opinion = |s: &str| list(&reviews).iter().any(|r| r["state"] == s);
    let changes =
        decision == "CHANGES_REQUESTED" || decision.is_empty() && opinion("CHANGES_REQUESTED");
    let waiting = yes(&requests) || decision == "REVIEW_REQUIRED";
    let review = if changes {
        "Changes requested"
    } else if decision == "APPROVED"
        || decision.is_empty() && !yes(&requests) && opinion("APPROVED")
    {
        "Approved"
    } else if waiting {
        "Awaiting review"
    } else if reviews.is_null() {
        "Review ?"
    } else {
        "No review"
    };
    if !requests.is_null() && !reviews.is_null() {
        p["reviewPending"] = json!(waiting || changes)
    }
    p["ci"] = json!(ci);
    p["checksState"] = json!(state);
    p["review"] = json!(review);
    p["attention"] = json!(failed > 0 || changes);
    p["readyToMerge"] = json!(status(&p, false) == "ready");
    Ok(p)
}

pub fn snapshot(a: &V) -> Result<V> {
    use std::collections::{BTreeSet, HashMap};
    let keyed = |rows: &V| -> Result<HashMap<String, V>> {
        list(rows)
            .iter()
            .map(|p| {
                Ok((
                    p["url"].as_str().ok_or("Missing PR URL")?.to_lowercase(),
                    p.clone(),
                ))
            })
            .collect()
    };
    let prior = keyed(&a["previous"])?;
    let found = keyed(&a["found"])?;
    let mut missing = yes(&a["missing"]);
    let mut urls: BTreeSet<_> = if missing { prior.keys() } else { found.keys() }
        .cloned()
        .collect();
    for url in list(&a["tracked"]) {
        urls.insert(url.as_str().ok_or("Invalid tracked URL")?.to_owned());
    }
    let mut prs = vec![];
    for url in urls {
        if let Some(pr) = a["known"].get(&url) {
            prs.push(pr.clone());
        } else {
            missing = true;
            prs.push(prior.get(&url).or_else(||found.get(&url)).cloned().unwrap_or_else(||
                json!({"url":url,"number":url.rsplit('/').next(),"state":"?","title":"Unavailable"})));
        }
    }
    // Summary uses URL order to break ties. The on-disk snapshot uses newest first.
    let summary = summary(&prs, missing);
    prs.sort_by(|a, b| string(&b["createdAt"]).cmp(string(&a["createdAt"])));
    for pr in &mut prs {
        pr["status"] = json!(status(pr, missing))
    }
    let refreshed = if missing { &a["refreshed"] } else { &a["now"] };
    Ok(
        json!({"summary":summary,"snapshot":{"prs":prs,"stale":missing,"attempted_at":a["now"],
        "refreshed_at":refreshed,"status":aggregate(&prs,missing)}}),
    )
}

pub fn number(p: &V) -> String {
    match &p["number"] {
        V::String(s) => s.clone(),
        v => v.to_string(),
    }
}

pub fn summary(prs: &[V], missing: bool) -> String {
    let states: Vec<_> = prs
        .iter()
        .map(|p| match string(&p["state"]) {
            "OPEN" if yes(&p["isDraft"]) => "Draft",
            "OPEN" => "Open",
            "MERGED" => "Merged",
            "CLOSED" => "Closed",
            _ => "?",
        })
        .collect();
    let mut text = match prs {
        [one] => format!("#{} {}", number(one), states[0]),
        [] => return if missing { "PR ?" } else { "—" }.to_owned(),
        _ => ["Open", "Draft", "Merged", "Closed", "?"]
            .into_iter()
            .filter_map(|s| {
                let n = states.iter().filter(|v| **v == s).count();
                (n > 0).then(|| format!("{n} {s}"))
            })
            .collect::<Vec<_>>()
            .join("  "),
    };
    let mut live = prs
        .iter()
        .filter(|p| p["state"] == "OPEN" && (yes(&p["ci"]) || yes(&p["review"])));
    if let Some(p) = live
        .clone()
        .find(|p| yes(&p["attention"]))
        .or_else(|| live.next())
    {
        text.push_str("  ");
        if prs.len() > 1 {
            text.push_str(&format!("#{} ", number(p)))
        }
        text.push_str(
            &[string(&p["ci"]), string(&p["review"])]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("  "),
        );
    } else if prs.len() > 1 {
        let newest = prs
            .iter()
            .map(|p| string(&p["createdAt"]))
            .max()
            .unwrap_or_default();
        if !newest.is_empty() {
            if let Some(p) = prs.iter().find(|p| p["createdAt"] == newest) {
                text.push_str(&format!("  latest #{}", number(p)))
            }
        }
    }
    if missing {
        format!("Stale · {text}")
    } else {
        text
    }
}

pub fn run(a: &V) -> Result<V> {
    match string(&a["op"]) {
        "snapshot" => snapshot(a),
        "summary" => Ok(json!(summary(list(&a["prs"]), yes(&a["missing"])))),
        "status" => Ok(json!(evidence(&a["pr"], yes(&a["stale"])))),
        "aggregate" => Ok(json!(aggregate(list(&a["prs"]), yes(&a["stale"])))),
        "summarize" => summarize(a["pr"].clone()),
        _ => Err("Unknown pull request operation".into()),
    }
}

#[test]
fn shared_cases() {
    let cases: V = serde_json::from_str(include_str!("../../tests/rex-pr-status.json")).unwrap();
    for case in list(&cases) {
        let prs = list(&case["prs"]);
        let stale = yes(&case["stale"]);
        assert_eq!(case["aggregate"], aggregate(prs, stale));
        assert_eq!(
            case["statuses"],
            json!(prs.iter().map(|p| status(p, stale)).collect::<Vec<_>>())
        );
    }
}
