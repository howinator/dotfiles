//! GitHub is authoritative for both endpoints of the diff. Nothing from the
//! display cache or the reviewer's response can substitute for these checks.
use super::*;

// Only the endpoints are needed for the prompt and its immediate recheck.
// The supervisor always loads the full checks and review evidence below.
const TARGET: &str = r#"query($owner:String!, $repo:String!, $number:Int!) {
  repository(owner:$owner,name:$repo) {
    pullRequest(number:$number) { url state headRefOid headRef { target { oid } } baseRefName baseRefOid baseRef { target { oid } } }
  }
}"#;

macro_rules! review_query {
    ($extra:literal) => {
        concat!(r#"query($owner:String!, $repo:String!, $number:Int!) {
  repository(owner:$owner,name:$repo) {
    pullRequest(number:$number) {
      url state headRefName isCrossRepository headRefOid headRef { target { oid } } baseRefName baseRefOid baseRef { target { oid } } mergeCommit { oid } isDraft mergeStateStatus reviewDecision
      potentialMergeCommit { oid parents(first:2) { totalCount nodes { oid } } }
      reviewRequests(first:1) { totalCount }
      latestReviews(first:100) { totalCount nodes { state commit { oid } } }
      commits(last:1) { nodes { commit { oid statusCheckRollup { state } "#, $extra, r#" } } }
    }
  }
}"#)
    };
}

const QUERY: &str = review_query!("");
const SUBMISSION: &str = review_query!(
    r#"
    checkSuites(first:100) {
        totalCount nodes { status conclusion workflowRun { databaseId runAttempt } }
    }
"#
);

pub(super) fn coordinates(url: &str) -> App<(&str, &str, &str)> {
    let parts = graphql::PR_URL.captures(url).ok_or("Invalid GitHub PR")?;
    let (owner, repo) = parts.get(1).unwrap().as_str().split_once('/').unwrap();
    if [owner, repo].iter().any(|name| matches!(*name, "." | "..")) {
        return Err("Invalid GitHub PR".into());
    }
    Ok((owner, repo, parts.get(2).unwrap().as_str()))
}
pub(super) fn oid(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
// A remote-only grant requires affirmative evidence. Neither a null rollup
// nor an approval carried over from a previous head is enough.
pub(super) fn remote_ready(pr: &V) -> App<()> {
    ready(pr)?;
    if pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] != "SUCCESS" {
        return Err(failed(
            "CI missing",
            "Remote merge requires successful CI for this head.",
        ));
    }
    if !list(&pr["latestReviews"]["nodes"])
        .iter()
        .any(|r| r["state"] == "APPROVED" && r["commit"]["oid"] == pr["headRefOid"])
    {
        return Err(failed(
            "Approval missing",
            "Remote merge requires GitHub approval of this head.",
        ));
    }
    Ok(())
}
pub(super) fn remote_target(url: &str) -> App<V> {
    let pr = get(url, QUERY)?;
    remote_ready(&pr)?;
    Ok(pr)
}

pub(super) fn target(url: &str) -> App<V> {
    get(url, TARGET)
}

fn get(url: &str, query: &str) -> App<V> {
    let pr = fetch(url, query)?;
    if pr["state"] != "OPEN" {
        return Err("PR no longer open".into());
    }
    Ok(pr)
}
pub(super) fn observe(url: &str) -> App<V> {
    fetch(url, QUERY)
}
fn fetch(url: &str, query: &str) -> App<V> {
    let (owner, repo, number) = coordinates(url)?;
    let output = support::run(
        "gh",
        &[
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "-f",
            &format!("query={query}"),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("repo={repo}"),
            "-F",
            &format!("number={number}"),
        ],
    )?;
    let mut value: V = serde_json::from_str(&output)?;
    let errors = yes(&value["errors"]);
    let pr = &mut value["data"]["repository"]["pullRequest"];
    // baseRefOid may describe the PR's original base even after main moves.
    if ci::owns(url) && pr["state"] == "OPEN" {
        if pr["headRef"]["target"]["oid"] != pr["headRefOid"] {
            return Err("Cannot verify the live PR head.".into());
        }
        pr["baseRefOid"] = pr["baseRef"]["target"]["oid"].clone();
    }
    if errors
        || !string(&pr["url"]).eq_ignore_ascii_case(url)
        || string(&pr["baseRefName"]).is_empty()
        || !oid(string(&pr["headRefOid"]))
        || !oid(string(&pr["baseRefOid"]))
    {
        return Err("Cannot verify open PR, head and base. Refresh checks.".into());
    }
    Ok(value["data"]["repository"]["pullRequest"].take())
}

pub(super) fn revision(pr: &V) -> (&V, &V, &V) {
    (&pr["headRefOid"], &pr["baseRefName"], &pr["baseRefOid"])
}

// Findings still describe the same head after the base tip advances.
// Retargeting or replacing the head invalidates their delivery.
pub(super) fn verify_target(job: &V) -> App<V> {
    check_target(job, QUERY)
}

fn check_target(job: &V, query: &str) -> App<V> {
    Settings::verify(job)?;
    let pr = get(field(job, "url")?, query).map_err(|e| failed("GitHub unavailable", e))?;
    if pr["headRefOid"] != job["head"] || pr["baseRefName"] != job["base"] {
        let reason = if pr["headRefOid"] != job["head"] {
            "PR head changed"
        } else {
            "PR base changed"
        };
        return Err(failed(reason, format!("{reason}. Request a fresh review.")));
    }
    Ok(pr)
}

pub(super) fn verify(job: &V) -> App<V> {
    check_revision(job, QUERY)
}

pub(super) fn submission(job: &V) -> App<V> {
    check_revision(job, SUBMISSION)
}

fn check_revision(job: &V, query: &str) -> App<V> {
    let pr = check_target(job, query)?;
    if pr["baseRefOid"] != job["base_oid"] {
        return Err(failed(
            "PR base changed",
            "PR base changed. Request a fresh review.",
        ));
    }
    Ok(pr)
}

pub(super) fn record_gate_failure(extra: &mut V, error: Error) {
    let reason = error
        .downcast_ref::<CheckFailure>()
        .map_or("GitHub blocked", |failure| failure.reason);
    extra["failure_reason"] = json!(reason);
    extra["error"] = json!(error.to_string().chars().take(300).collect::<String>());
}

// The diff and both endpoints are already pinned. Let dotfiles reviewers
// return findings while CI runs, including on subsequent automatic rounds.
pub(super) fn preflight(pr: &V) -> App<()> {
    if ci::owns(string(&pr["url"])) {
        return Ok(());
    }
    ready(pr)
}

pub(super) fn ready(pr: &V) -> App<()> {
    let [record] = list(&pr["commits"]["nodes"]) else {
        return Err(failed(
            "Head unverified",
            "GitHub did not return a single head commit.",
        ));
    };
    let commit = &record["commit"];
    if commit["oid"] != pr["headRefOid"] {
        return Err(failed(
            "CI head mismatch",
            "GitHub checks refer to another commit.",
        ));
    }
    let checks = commit
        .get("statusCheckRollup")
        .ok_or_else(|| failed("CI unknown", "GitHub check status missing."))?;
    if checks.is_null() && ci::owns(string(&pr["url"])) {
        return Err(failed(
            "CI missing",
            "Dotfiles requires a successful CI rollup.",
        ));
    }
    if !checks.is_null() && checks["state"] != "SUCCESS" {
        let reason = match string(&checks["state"]) {
            "PENDING" | "EXPECTED" => "CI pending",
            "FAILURE" => "CI failed",
            "ERROR" => "CI error",
            _ => "CI unknown",
        };
        return Err(failed(
            reason,
            format!("GitHub checks: {}", checks["state"]),
        ));
    }
    if pr["isDraft"] != false {
        return Err(failed(
            "Draft status blocked",
            "GitHub did not confirm a non-draft PR.",
        ));
    }
    if pr["reviewRequests"]["totalCount"].as_u64() != Some(0) {
        return Err(failed(
            "Review pending",
            "GitHub review requests pending or unavailable.",
        ));
    }
    let reviews = &pr["latestReviews"];
    let nodes = reviews["nodes"]
        .as_array()
        .ok_or_else(|| failed("Reviews unknown", "GitHub reviews missing."))?;
    if reviews["totalCount"].as_u64() != Some(nodes.len() as u64) {
        return Err(failed(
            "Reviews incomplete",
            "GitHub review list incomplete.",
        ));
    }
    for review in nodes {
        if !matches!(
            string(&review["state"]),
            "APPROVED" | "COMMENTED" | "DISMISSED"
        ) {
            return Err(failed(
                "Review blocked",
                format!("GitHub review: {}", review["state"]),
            ));
        }
    }
    let decision = pr
        .get("reviewDecision")
        .ok_or_else(|| failed("Review unknown", "GitHub review decision missing."))?;
    if !decision.is_null() && decision != "APPROVED" {
        return Err(failed(
            "Review blocked",
            format!("GitHub review decision: {decision}"),
        ));
    }
    if pr["mergeStateStatus"] != "CLEAN" {
        let reason = match string(&pr["mergeStateStatus"]) {
            "DIRTY" => "Conflicts",
            "BEHIND" => "Branch behind",
            "BLOCKED" => "GitHub blocked",
            _ => "Mergeability unknown",
        };
        return Err(failed(
            reason,
            format!("GitHub merge state: {}", pr["mergeStateStatus"]),
        ));
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct Grant<'a> {
    url: &'a str,
    thread: &'a str,
    agent: Reviewer<'a>,
    merge: bool,
    approve: bool,
    passed: bool,
    #[serde(default)]
    verified: bool,
    required: Vec<Vec<&'a str>>,
}
#[derive(serde::Deserialize)]
struct Reviewer<'a> {
    thread: &'a str,
}

pub(super) struct AuthorizedMerge<'a>(&'a mut V);
pub(super) fn authorize(job: &mut V) -> App<AuthorizedMerge<'_>> {
    use serde::Deserialize;
    Settings::verify(job)?;
    if remote(job) {
        if job["merge"] != true || job["required"] != json!([]) || Settings::saved(job)?.graphite()
        {
            return Err("Invalid remote merge request".into());
        }
        return Ok(AuthorizedMerge(job));
    }
    let g = Grant::deserialize(&*job).map_err(|_| "No authorization or passing review")?;
    if !g.merge
        || !agents::uuid(g.thread)
        || g.thread == g.agent.thread
        || !g.approve
        || !g.passed
        || (!ci::owns(g.url) && (!g.verified || g.required.is_empty()))
        || job["review_outcome"] != "Approved"
        || yes(&job["blocking"])
        || yes(&job["verification_blocker"])
        || json!(g.required) != fork::test_plan(g.url)?
    {
        return Err("No authorization or passing review".into());
    }
    Ok(AuthorizedMerge(job))
}
// Consume the exclusive grant and revalidate immediately before the locked transition.
pub(super) fn merge(
    AuthorizedMerge(job): AuthorizedMerge<'_>,
    extra: &mut V,
) -> App<ReviewOutcome> {
    let url = field(job, "url")?.to_owned();
    let pr = if ci::owns(&url) {
        match ci::wait(job) {
            Ok(pr) => pr,
            Err(reason) => {
                if reason.downcast_ref::<CheckFailure>().is_some_and(|e| {
                    matches!(
                        e.reason,
                        "PR head changed"
                            | "PR base changed"
                            | "GitHub unavailable"
                            | "Lead changed"
                            | "Lead unverified"
                            | "Lead owns PR"
                            | "Review expired"
                    )
                }) {
                    return Err(reason);
                }
                record_gate_failure(extra, reason);
                return Ok(ReviewOutcome::MergeBlocked);
            }
        }
    } else {
        live(job)?;
        verify(job)?
    };
    let gate = if remote(job) {
        remote_ready(&pr)
    } else {
        ready(&pr)
    };
    if let Err(reason) = gate {
        record_gate_failure(extra, reason);
        return Ok(ReviewOutcome::MergeBlocked);
    }
    let (owner, repo, n) = coordinates(&url)?;
    timing::enter(job, Stage::Merge, json!({"state":"Merging"}))?;
    let output = support::run(
        "gh",
        &[
            "api",
            "--hostname",
            "github.com",
            "--method",
            "PUT",
            &format!("repos/{owner}/{repo}/pulls/{n}/merge"),
            "-f",
            &format!("sha={}", field(job, "head")?),
            "-f",
            "merge_method=squash",
        ],
    )
    .map_err(|_| "Merge not confirmed. Check GitHub before retrying.")?;
    let result: V = serde_json::from_str(&output)?;
    if result["merged"] != true || !oid(string(&result["sha"])) {
        return Err("Merge not confirmed".into());
    }
    extra["commit"] = result["sha"].clone();
    Ok(ReviewOutcome::Merged)
}

#[test]
fn require_positive_merge_evidence() {
    let ok = json!({"commits":{"nodes":[{"commit":{"oid":"a","statusCheckRollup":null}}]},
        "reviewRequests":{"totalCount":0},"headRefOid":"a","isDraft":false,"mergeStateStatus":"CLEAN",
        "latestReviews":{"nodes":[],"totalCount":0},"reviewDecision":null});
    ready(&ok).unwrap();
    for k in ok.as_object().unwrap().keys() {
        let mut pr = ok.clone();
        remove(&mut pr, k);
        assert!(ready(&pr).is_err(), "{k}");
    }
    for state in ["PENDING", "FAILURE", "ERROR", "EXPECTED", ""] {
        let mut pr = ok.clone();
        pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = json!({"state":state});
        assert!(ready(&pr).is_err(), "{state}");
    }
    let mut pr = ok;
    pr["latestReviews"] = json!({"nodes":[{"state":"CHANGES_REQUESTED"}],"totalCount":1});
    assert!(ready(&pr).is_err());
}
