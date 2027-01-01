use super::*;

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PrStatus {
    Reviewing,
    Unknown,
    Blocked,
    Draft,
    Ready,
    Merged,
    Closed,
}
#[derive(PartialEq)]
pub enum Evidence {
    Calculating,
    Final(PrStatus),
}

impl PrStatus {
    pub fn presentation(self) -> (Option<&'static str>, u8) {
        use terminal::{GOOD, MUTED, NOTE, PURPLE};
        use PrStatus::*;
        match self {
            Reviewing => (Some("reviewing"), terminal::ACCENT),
            Unknown => (None, MUTED),
            Blocked => (Some("blocked"), NOTE),
            Draft => (Some("draft"), 0),
            Ready => (Some("ready"), GOOD),
            Merged => (Some("merged"), PURPLE),
            Closed => (Some("closed"), MUTED),
        }
    }
    fn rank(self) -> u8 {
        use PrStatus::*;
        match self {
            Reviewing => 0,
            Unknown => 1,
            Blocked => 2,
            Draft => 3,
            Ready => 4,
            Closed => 5,
            Merged => 6,
        }
    }

    pub fn review_prefix(self) -> String {
        match self {
            Self::Reviewing => format!("{} ", self.icon()),
            Self::Blocked
            | Self::Ready
            | Self::Unknown
            | Self::Draft
            | Self::Merged
            | Self::Closed => String::new(),
        }
    }

    pub fn icon(self) -> &'static str {
        self.presentation()
            .0
            .map(|key| attention::ICONS[key])
            .unwrap_or_default()
    }
}

pub fn status(p: &V, stale: bool) -> PrStatus {
    priority::pull_policy(p, stale).0
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pull<'a> {
    state: &'a str,
    stale: Option<bool>,
    incomplete: Option<bool>,
    is_draft: Option<bool>,
    merge_state_status: Option<&'a str>,
    mergeable: Option<&'a str>,
    attention: Option<bool>,
    review_decision: Option<&'a str>,
    review_pending: Option<bool>,
    checks_state: Option<&'a str>,
}
pub fn evidence(p: &V, stale: bool) -> Evidence {
    use serde::Deserialize;
    let Ok(p) = Pull::deserialize(p) else {
        return Evidence::Final(PrStatus::Unknown);
    };
    p.evidence(stale)
}
impl Pull<'_> {
    fn evidence(&self, stale: bool) -> Evidence {
        if stale || self.stale == Some(true) || self.incomplete == Some(true) {
            return Evidence::Final(PrStatus::Unknown);
        }
        match self.state {
            "CLOSED" => return Evidence::Final(PrStatus::Closed),
            "MERGED" => return Evidence::Final(PrStatus::Merged),
            "OPEN" => {}
            _ => return Evidence::Final(PrStatus::Unknown),
        }
        if self.is_draft == Some(true) {
            return Evidence::Final(PrStatus::Draft);
        }
        let merge = self.merge_state_status.unwrap_or_default();
        let possible = self.mergeable.unwrap_or_default();
        if self.attention == Some(true)
            || possible == "CONFLICTING"
            || matches!(
                merge,
                "BLOCKED" | "BEHIND" | "DIRTY" | "UNSTABLE" | "HAS_HOOKS"
            )
            || matches!(
                self.review_decision.unwrap_or_default(),
                "CHANGES_REQUESTED" | "REVIEW_REQUIRED"
            )
            || self.review_pending == Some(true)
            || matches!(self.checks_state.unwrap_or_default(), "FAILED" | "PENDING")
        {
            return Evidence::Final(PrStatus::Blocked);
        }
        if self.checks_state == Some("PASSED")
            && self.review_pending == Some(false)
            && self.is_draft == Some(false)
        {
            if merge == "CLEAN" && possible == "MERGEABLE" {
                return Evidence::Final(PrStatus::Ready);
            }
            if !merge.is_empty() && !possible.is_empty() && [merge, possible].contains(&"UNKNOWN") {
                return Evidence::Calculating;
            }
        }
        Evidence::Final(PrStatus::Unknown)
    }
}
pub fn aggregate(prs: &[V], stale: bool) -> PrStatus {
    aggregate_iter(prs.iter(), stale)
}

pub fn aggregate_iter<'a>(prs: impl Iterator<Item = &'a V>, stale: bool) -> PrStatus {
    use PrStatus::*;
    // An uncertain merge must not be covered by another PR's running review.
    let mut best = None;
    for pr in prs {
        if yes(&pr["rexVerify"]) && !matches!(string(&pr["state"]), "MERGED" | "CLOSED") {
            return Blocked;
        }
        let current = status(pr, stale);
        if best.is_none_or(|prior: PrStatus| current.rank() < prior.rank()) {
            best = Some(current);
        }
    }
    match best {
        None | Some(Closed | Unknown) => Unknown,
        Some(s @ (Reviewing | Ready | Blocked | Draft | Merged)) => s,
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
    if waiting || changes || (!requests.is_null() && !reviews.is_null()) {
        p["reviewPending"] = json!(waiting || changes)
    }
    p["ci"] = json!(ci);
    p["checksState"] = json!(state);
    p["review"] = json!(review);
    p["attention"] =
        json!(failed > 0 || changes || rebase::status(&p) == rebase::Mergeability::Conflict);
    p["readyToMerge"] = json!(status(&p, false) == PrStatus::Ready);
    Ok(p)
}

// Older snapshots stored only the review label for latestReviews.
pub fn changes_requested(p: &V) -> bool {
    p["reviewDecision"] == "CHANGES_REQUESTED"
        || (string(&p["reviewDecision"]).is_empty() && p["review"] == "Changes requested")
}
// Attention selects a PR. Only structured evidence establishes its reason.
// Keep the sidebar fallback for older snapshots in codex-status.lua in sync.
pub fn compact_alert(p: &V) -> &'static str {
    let signals = alerts(p);
    if signals.conflict {
        "Conflicts"
    } else if signals.ci && yes(&p["incomplete"]) {
        "CI fail"
    } else if signals.changes {
        "Changes"
    } else if signals.ci {
        "CI fail"
    } else {
        "PR alert"
    }
}

pub fn review_requested(pr: &V) -> bool {
    yes(&pr["reviewPending"]) || pr["reviewDecision"] == "REVIEW_REQUIRED"
}

// A base update is a replaceable status. A partial CLEAN supersedes
// BEHIND, while a missing or still-calculating field gives no answer.
pub fn base_update(pr: &V) -> Option<bool> {
    let state = pr["mergeStateStatus"].as_str()?;
    (!state.is_empty() && state != "UNKNOWN").then_some(state == "BEHIND")
}

// Partial responses can prove a problem but cannot certify its resolution.
// Combine each negative signal independently with the eligible prior result.
pub struct Alerts {
    pub ci: bool,
    pub conflict: bool,
    pub behind: bool,
    pub changes: bool,
    pub review: bool,
    pub attention: bool,
}

pub fn alerts(pr: &V) -> Alerts {
    let evidence = [pr, &pr["rexPriorAlerts"]];
    let ci = evidence.iter().any(|p| p["checksState"] == "FAILED");
    let changes = evidence.iter().any(|p| changes_requested(p));
    Alerts {
        ci,
        changes,
        behind: evidence
            .iter()
            .find_map(|p| base_update(p))
            .unwrap_or(false),
        review: evidence.iter().any(|p| review_requested(p)),
        conflict: evidence
            .iter()
            .any(|p| p["mergeable"] == "CONFLICTING" || p["mergeStateStatus"] == "DIRTY"),
        attention: ci || changes || evidence.iter().any(|p| yes(&p["attention"])),
    }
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
            prs.push(github::publish(
                pr,
                prior.get(&url.to_lowercase()),
                a["refreshed"].as_f64().unwrap_or_default(),
            ));
        } else {
            missing = true;
            prs.push(prior.get(&url).or_else(||found.get(&url)).cloned().unwrap_or_else(||
                json!({"url":url,"number":url.rsplit('/').next(),"state":"?","title":"Unavailable"})));
        }
    }
    // Preserve creation order on disk for the explicit newest-PR shortcut.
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
    let states: Vec<_> = prs.iter().map(attention::pr_state).collect();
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
    let live = prs
        .iter()
        .filter(|p| p["state"] == "OPEN" && (yes(&p["ci"]) || yes(&p["review"])));
    if let Some(p) = live.min_by_key(|p| priority::pull_key(p, missing)) {
        text.push_str("  ");
        if prs.len() > 1 {
            text.push_str(&format!("#{} ", number(p)))
        }
        if rebase::status(p) == rebase::Mergeability::Conflict {
            text.push_str("Conflicts · Rebase needed  ")
        }
        text.push_str(&attention::checks(p));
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

#[test]
fn shared_cases() {
    let cases: V = serde_json::from_str(include_str!("../../tests/rex-pr-status.json")).unwrap();
    for case in list(&cases) {
        let prs = list(&case["prs"]);
        let stale = yes(&case["stale"]);
        assert_eq!(case["aggregate"], json!(aggregate(prs, stale)));
        assert_eq!(
            case["statuses"],
            json!(prs.iter().map(|p| status(p, stale)).collect::<Vec<_>>())
        );
    }
}

#[test]
fn failed_refresh_preserves_evidence_and_tracks_unknown_urls() {
    let result = snapshot(&json!({
        "previous":[{"url":"https://example.org/A/1","number":1,"state":"OPEN",
            "createdAt":"2026-01-01","attention":true}],
        "tracked":["https://example.org/a/2"],"known":{},"found":[],
        "missing":true,"refreshed":12,"now":34
    }))
    .unwrap();
    let saved = &result["snapshot"];
    assert_eq!(saved["stale"], true);
    assert_eq!(saved["refreshed_at"], 12);
    assert_eq!(saved["attempted_at"], 34);
    assert_eq!(saved["prs"][0]["attention"], true);
    assert_eq!(saved["prs"][1]["number"], "2");
    assert_eq!(saved["prs"][1]["state"], "?");
    assert!(string(&result["summary"]).contains('?'));
}

#[test]
fn attention_does_not_imply_ci_failure() {
    for (mergeable, review, conclusion, label) in [
        ("CONFLICTING", "APPROVED", "SUCCESS", "Conflicts"),
        ("CONFLICTING", "CHANGES_REQUESTED", "FAILURE", "Conflicts"),
        ("MERGEABLE", "CHANGES_REQUESTED", "FAILURE", "Changes"),
        ("MERGEABLE", "APPROVED", "FAILURE", "CI fail"),
    ] {
        let row = summarize(json!({"state":"OPEN","mergeable":mergeable,
            "reviewDecision":review,"statusCheckRollup":[{"conclusion":conclusion}]}))
        .unwrap();
        assert_eq!(row["attention"], true);
        assert_eq!(compact_alert(&row), label);
        if conclusion == "SUCCESS" {
            assert_eq!(row["checksState"], "PASSED");
            assert!(summary(&[row], false).contains("Conflicts · Rebase needed  CI passed"));
        }
    }
    assert_eq!(compact_alert(&json!({"attention":true})), "PR alert");
}
