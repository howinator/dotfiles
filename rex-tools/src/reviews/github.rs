//! GitHub is authoritative for both endpoints of the diff. Nothing from the
//! display cache or the reviewer's response can substitute for these checks.
use super::*;

const QUERY: &str = r#"query($owner:String!, $repo:String!, $number:Int!) {
  repository(owner:$owner,name:$repo) {
    pullRequest(number:$number) {
      url state headRefOid baseRefName baseRefOid isDraft mergeStateStatus reviewDecision
      reviewRequests(first:1) { totalCount }
      latestReviews(first:100) { totalCount nodes { state } }
      commits(last:1) { nodes { commit { oid statusCheckRollup { state } } } }
    }
  }
}"#;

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
pub(super) fn get(url: &str) -> App<V> {
    let (owner, repo, number) = coordinates(url)?;
    let output = support::run(
        "gh",
        &[
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "-f",
            &format!("query={QUERY}"),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("repo={repo}"),
            "-F",
            &format!("number={number}"),
        ],
    )?;
    let mut value: V = serde_json::from_str(&output)?;
    let pr = &value["data"]["repository"]["pullRequest"];
    if yes(&value["errors"])
        || pr["state"] != "OPEN"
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

pub(super) fn verify(job: &V) -> App<V> {
    let pr = get(field(job, "url")?)?;
    if revision(&pr) != (&job["head"], &job["base"], &job["base_oid"]) {
        return Err("PR head or base changed. Request a fresh review.".into());
    }
    Ok(pr)
}

fn ready(pr: &V) -> bool {
    let [record] = list(&pr["commits"]["nodes"]) else {
        return false;
    };
    let commit = &record["commit"];
    let reviews = &pr["latestReviews"];
    let Some(nodes) = reviews["nodes"].as_array() else {
        return false;
    };
    let Some(checks) = commit.get("statusCheckRollup") else {
        return false;
    };
    pr["reviewRequests"]["totalCount"].as_u64() == Some(0)
        && commit["oid"] == pr["headRefOid"]
        && (checks.is_null() || checks["state"] == "SUCCESS")
        && pr["isDraft"] == false
        && pr["mergeStateStatus"] == "CLEAN"
        && reviews["totalCount"].as_u64() == Some(nodes.len() as u64)
        && nodes
            .iter()
            .all(|r| matches!(string(&r["state"]), "APPROVED" | "COMMENTED" | "DISMISSED"))
        && pr
            .get("reviewDecision")
            .is_some_and(|d| d.is_null() || d == "APPROVED")
}

#[derive(serde::Deserialize)]
struct Grant<'a> {
    url: &'a str,
    thread: &'a str,
    agent: Reviewer<'a>,
    merge: bool,
    approve: bool,
    passed: bool,
    verified: bool,
    commands: Vec<&'a str>,
    required: Vec<Vec<&'a str>>,
}
#[derive(serde::Deserialize)]
struct Reviewer<'a> {
    thread: &'a str,
}

pub(super) struct AuthorizedMerge<'a>(&'a mut V);
pub(super) fn authorize(job: &mut V) -> App<AuthorizedMerge<'_>> {
    use serde::Deserialize;
    let g = Grant::deserialize(&*job).map_err(|_| "No authorization or passing review")?;
    if !g.merge
        || !agents::uuid(g.thread)
        || g.thread == g.agent.thread
        || !g.approve
        || !g.passed
        || g.commands.is_empty()
        || !g.verified
        || g.required.is_empty()
        || json!(g.required) != fork::test_plan(g.url)?
    {
        return Err("No authorization or passing review".into());
    }
    Ok(AuthorizedMerge(job))
}
// Consume the exclusive grant and revalidate immediately before the locked transition.
pub(super) fn merge(AuthorizedMerge(job): AuthorizedMerge<'_>) -> App<String> {
    let url = field(job, "url")?.to_owned();
    live(job)?;
    if !ready(&verify(job)?) {
        return Err("GitHub checks, reviews or mergeability not clear".into());
    }
    let (owner, repo, n) = coordinates(&url)?;
    update(job, json!({"state":"Merging"}))?;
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
    Ok(field(&result, "sha")?.to_owned())
}

#[test]
fn require_positive_merge_evidence() {
    let ok = json!({"commits":{"nodes":[{"commit":{"oid":"a","statusCheckRollup":null}}]},
        "reviewRequests":{"totalCount":0},"headRefOid":"a","isDraft":false,"mergeStateStatus":"CLEAN",
        "latestReviews":{"nodes":[],"totalCount":0},"reviewDecision":null});
    assert!(ready(&ok));
    for k in ok.as_object().unwrap().keys() {
        let mut pr = ok.clone();
        remove(&mut pr, k);
        assert!(!ready(&pr), "{k}");
    }
    for state in ["PENDING", "FAILURE", "ERROR", "EXPECTED", ""] {
        let mut pr = ok.clone();
        pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = json!({"state":state});
        assert!(!ready(&pr), "{state}");
    }
    let mut pr = ok;
    pr["latestReviews"] = json!({"nodes":[{"state":"CHANGES_REQUESTED"}],"totalCount":1});
    assert!(!ready(&pr));
}
