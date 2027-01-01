//! GitHub is authoritative for both endpoints of the diff. Nothing from the
//! display cache or the reviewer's response can substitute for these checks.
use super::*;

// Only the endpoints are needed for the prompt and its immediate recheck.
// The supervisor always loads the full checks and review evidence below.
const TARGET: &str = r#"query($owner:String!, $repo:String!, $number:Int!) {
  repository(owner:$owner,name:$repo) {
    pullRequest(number:$number) { url state headRefName isCrossRepository mergeable mergeStateStatus headRefOid headRef { target { oid } } baseRefName baseRefOid baseRef { target { oid } } }
  }
}"#;

macro_rules! review_query {
    ($extra:literal) => {
        concat!(r#"query($owner:String!, $repo:String!, $number:Int!) {
  repository(owner:$owner,name:$repo) {
    pullRequest(number:$number) {
      url state headRefName isCrossRepository headRefOid headRef { target { oid } } baseRefName baseRefOid baseRef { target { oid } } mergeCommit { oid } mergeable isDraft mergeStateStatus reviewDecision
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
pub(crate) fn oid(s: &str) -> bool {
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

pub(crate) fn target(url: &str) -> App<V> {
    get(url, TARGET)
}

fn get(url: &str, query: &str) -> App<V> {
    let pr = fetch(url, query)?;
    if pr["state"] != "OPEN" {
        return Err("PR no longer open".into());
    }
    Ok(pr)
}
// Read the child and its actual base ref together. The registry can tell
// us about outstanding work, but cannot establish which PR owns a branch.
pub(crate) fn rebase_target(url: &str) -> App<V> {
    const STACK: &str = r#"query($owner:String!, $repo:String!, $number:Int!) {
      repository(owner:$owner,name:$repo) {
        pullRequest(number:$number) {
          ...Endpoints mergeable mergeStateStatus
          baseRef {
            name
            repository { defaultBranchRef { name } }
            open: associatedPullRequests(first:20,states:[OPEN]) {
              pageInfo { hasNextPage }
              nodes { ...Endpoints }
            }
            recent: associatedPullRequests(first:1,states:[CLOSED,MERGED],orderBy:{field:CREATED_AT,direction:DESC}) {
              nodes { ...Endpoints }
            }
          }
        }
      }
    }
    fragment Endpoints on PullRequest {
      url state headRefOid headRef { target { oid } } baseRefName baseRefOid baseRef { target { oid } } headRefName isCrossRepository
    }"#;
    fetch(url, STACK)
}

// The repository default is the stack boundary at every depth. Outgoing
// release PRs do not make it dependent on their target branches.
pub(crate) fn stack_root(child: &V) -> App<&str> {
    let base = &child["baseRef"];
    if base["name"] != field(child, "baseRefName")? {
        return Err("Cannot verify live base branch".into());
    }
    field(&base["repository"]["defaultBranchRef"], "name")
        .map_err(|_| "Cannot verify repository default branch".into())
}

pub(crate) fn stack_parent(child: &V) -> App<Option<&V>> {
    let base = &child["baseRef"];
    let branch = field(child, "baseRefName")?;
    if branch == stack_root(child)? {
        return Ok(None);
    }
    if base["open"]["pageInfo"]["hasNextPage"] != false {
        return Err("Cannot verify all open parent PRs".into());
    }
    let (owner, repo, _) = coordinates(field(child, "url")?)?;
    let mut current = None;
    let mut fork = None;
    for pr in base["open"]["nodes"]
        .as_array()
        .ok_or("Missing open parent PRs")?
    {
        if pr["isCrossRepository"] == true {
            fork = Some(pr);
            continue;
        }
        let (org, name, _) = coordinates(field(pr, "url")?)?;
        if !owner.eq_ignore_ascii_case(org)
            || !repo.eq_ignore_ascii_case(name)
            || pr["state"] != "OPEN"
            || pr["isCrossRepository"] != false
            || pr["headRefName"] != branch
            || !oid(string(&pr["headRefOid"]))
            || !oid(string(&pr["baseRefOid"]))
            || !yes(&pr["baseRefName"])
        {
            return Err("Cannot verify current parent PR".into());
        }
        if current.replace(pr).is_some() {
            return Err("Multiple open parent PRs · verify stack".into());
        }
    }
    if current.is_some() {
        return Ok(current);
    }
    let recent = base["recent"]["nodes"]
        .as_array()
        .ok_or("Missing parent history")?;
    let Some(pr) = recent.first() else {
        // A fork alone cannot establish that a parent is ready.
        return Ok(fork);
    };
    let (org, name, _) = coordinates(field(pr, "url")?)?;
    if !owner.eq_ignore_ascii_case(org)
        || !repo.eq_ignore_ascii_case(name)
        || !matches!(string(&pr["state"]), "CLOSED" | "MERGED")
        || pr["headRefName"] != branch
    {
        return Err("Cannot verify previous parent PR".into());
    }
    Ok(Some(pr))
}

fn fetch(url: &str, query: &str) -> App<V> {
    let (owner, repo, number) = coordinates(url)?;
    let owner = format!("owner={owner}");
    let repo = format!("repo={repo}");
    let number = format!("number={number}");
    let query = format!("query={query}");
    let args = [
        "api",
        "graphql",
        "--hostname",
        "github.com",
        "-f",
        &query,
        "-f",
        &owner,
        "-f",
        &repo,
        "-F",
        &number,
    ];
    let output = support::run("gh", &args)?;
    let mut value: V = serde_json::from_str(&output)?;
    if yes(&value["errors"]) {
        return Err("Cannot verify open PR, head and base. Refresh checks.".into());
    }
    let pr = &mut value["data"]["repository"]["pullRequest"];
    normalize_tips(url, pr)?;
    if ci::owns(url) {
        if let Some(parents) = pr["baseRef"]["open"]["nodes"].as_array_mut() {
            for parent in parents
                .iter_mut()
                .filter(|p| p["isCrossRepository"] == false)
            {
                live_tips(parent)?;
            }
        }
    }
    if !matches!(string(&pr["state"]), "OPEN" | "CLOSED" | "MERGED")
        || !string(&pr["url"]).eq_ignore_ascii_case(url)
        || (pr["state"] == "OPEN"
            && (string(&pr["baseRefName"]).is_empty()
                || !oid(string(&pr["headRefOid"]))
                || !oid(string(&pr["baseRefOid"]))))
    {
        return Err("Cannot verify open PR, head and base. Refresh checks.".into());
    }
    Ok(value["data"]["repository"]["pullRequest"].take())
}

pub(crate) fn normalize_tips(url: &str, pr: &mut V) -> App<()> {
    if ci::owns(url) {
        live_tips(pr)?;
    }
    Ok(())
}

fn live_tips(pr: &mut V) -> App<()> {
    // baseRefOid may describe the PR's original base even after main moves.
    if pr["state"] == "OPEN" {
        if !oid(string(&pr["headRefOid"])) || pr["headRef"]["target"]["oid"] != pr["headRefOid"] {
            return Err("Cannot verify the live PR head.".into());
        }
        if !oid(string(&pr["baseRef"]["target"]["oid"])) {
            return Err("Cannot verify the live PR base.".into());
        }
        pr["baseRefOid"] = pr["baseRef"]["target"]["oid"].clone();
    }

    Ok(())
}

pub(crate) fn revision(pr: &V) -> (&V, &V, &V) {
    (&pr["headRefOid"], &pr["baseRefName"], &pr["baseRefOid"])
}

// Findings still describe the same head after the base tip advances.
// Retargeting or replacing the head invalidates their delivery.
pub(super) fn verify_target(job: &V) -> App<V> {
    Settings::verify(job)?;
    let pr = get(field(job, "url")?, QUERY)
        .map_err(|e| gate_error(Gate::Offline, "GitHub unavailable", e))?;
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

pub(super) fn clean_start(pr: &V, branch: &V) -> bool {
    yes(branch)
        && pr["baseRefName"] == "main"
        && pr["headRefName"] == *branch
        && pr["isCrossRepository"] == false
        && pr["mergeable"] == "MERGEABLE"
        && pr["mergeStateStatus"] == "CLEAN"
}
pub(super) fn new_conflict(job: &V, pr: &V) -> bool {
    pr["headRefOid"] == job["head"]
        && pr["baseRefName"] == "main"
        && job["base"] == "main"
        && pr["baseRefOid"] != job["base_oid"]
        && pr["isCrossRepository"] == false
        && pr["headRefName"] == job["resolve_once"]["branch"]
        && pr["isDraft"] == false
        && rebase::status(pr) == rebase::Mergeability::Conflict
}
pub(super) fn observe(job: &V) -> App<V> {
    Settings::verify(job)?;
    get(field(job, "url")?, QUERY).map_err(|e| gate_error(Gate::Offline, "GitHub unavailable", e))
}
pub(super) fn verify_revision(job: &V, extra: &mut V) -> App<V> {
    check_revision(job, extra, observe(job)?)
}
// Capture merge diagnostics even for a changed revision, but never let
// readiness replace the verdict or its feedback for a matching revision.
pub(super) fn check_revision(job: &V, extra: &mut V, pr: V) -> App<V> {
    let target = merge_target(job);
    if job["merge"] == true {
        if let Some(reason) = rebase::reason(&pr) {
            extra["merge_block"] = json!(reason);
            if rebase::status(&pr) == rebase::Mergeability::Conflict {
                extra["conflict"] = json!(true);
                extra["conflict_at"] = json!(now());
                if let Ok(p) = load(field(job, "project")?) {
                    extra["files"] = json!(rebase::files(&p, job, &pr));
                }
            }
        }
    }
    if revision(&pr) != (&target["head"], &target["base"], &target["base_oid"])
        || (yes(&job["resolution"])
            && (pr["headRefName"] != job["resolve_once"]["branch"]
                || pr["isCrossRepository"] != false))
    {
        extra["revision_changed"] = json!(true);
        let reason = if pr["headRefOid"] != target["head"] {
            "PR head changed"
        } else {
            "PR base changed"
        };
        return Err(gate_error(
            if pr["headRefOid"] == target["head"] && pr["baseRefName"] == target["base"] {
                Gate::BaseMoved
            } else {
                Gate::Blocked
            },
            reason,
            format!("{reason}. Request a fresh review."),
        ));
    }
    if !job["auto"].is_null() && head_has_ci(&pr) {
        extra["require_ci"] = json!(true);
    }
    let commit = &pr["commits"]["nodes"][0]["commit"];
    if job["merge"] == true
        && !ci::owns(string(&job["url"]))
        && !yes(&extra["merge_block"])
        && commit["oid"] == pr["headRefOid"]
        && matches!(
            string(&commit["statusCheckRollup"]["state"]),
            "FAILURE" | "ERROR"
        )
    {
        extra["merge_block"] = json!("Merge blocked · CI failed · Fix checks");
    }
    Ok(pr)
}

pub(super) fn submission(job: &V, extra: &mut V) -> App<V> {
    Settings::verify(job)?;
    let pr = get(field(job, "url")?, SUBMISSION)
        .map_err(|e| gate_error(Gate::Offline, "GitHub unavailable", e))?;
    check_revision(job, extra, pr)
}

// Revision and authorization are checked by the caller. Independent
// blockers outrank gaps in other evidence. Only polling may wait.
pub(super) enum Checks {
    Blocked(Error),
    Unavailable(Error),
    Pending(Error),
    Ready,
}

pub(super) fn checks(job: &V, pr: V, extra: &mut V) -> App<Checks> {
    let pr = check_revision(job, extra, pr)?;
    Ok(parked_gate(job, &pr))
}

// Dispatch is not submission. Keep known waits in the daemon. A completed
// rollup, even a failed one, may belong to a previous Actions attempt.
fn parked_gate(job: &V, pr: &V) -> Checks {
    if !ci::owns(string(&job["url"])) {
        return rebased_gate(job, pr);
    }
    if let Err(reason) = trusted_entry(pr) {
        return Checks::Blocked(reason);
    }
    match HeadCi::read(pr) {
        HeadCi::Pending(rollup) => Checks::Pending(ci_failure(rollup)),
        HeadCi::Absent | HeadCi::Unknown | HeadCi::Unverified => Checks::Unavailable(gate_error(
            Gate::Unknown,
            "CI unavailable",
            "Cannot verify checks for the rebased head.",
        )),
        HeadCi::Failed(_) | HeadCi::Passed => Checks::Ready,
    }
}

fn review_veto(pr: &V) -> App<()> {
    let reviews = &pr["latestReviews"];
    let decision = &pr["reviewDecision"];
    if pr["isDraft"] == true {
        return Err(failed("Draft status blocked", "PR is now a draft."));
    }
    if matches!(string(decision), "CHANGES_REQUESTED" | "REVIEW_REQUIRED") {
        return Err(gate_error(
            Gate::Approval,
            "Review blocked",
            format!("GitHub review decision: {decision}"),
        ));
    }
    if let Some(review) = list(&reviews["nodes"])
        .iter()
        .find(|r| matches!(string(&r["state"]), "CHANGES_REQUESTED" | "PENDING"))
    {
        return Err(gate_error(
            Gate::Approval,
            "Review blocked",
            format!("GitHub review: {}", review["state"]),
        ));
    }
    if pr["reviewRequests"]["totalCount"]
        .as_u64()
        .is_some_and(|n| n > 0)
    {
        return Err(gate_error(
            Gate::Approval,
            "Review pending",
            "GitHub review requests pending.",
        ));
    }
    Ok(())
}

fn rebased_gate(job: &V, pr: &V) -> Checks {
    use Checks::*;
    let reviews = &pr["latestReviews"];
    let merge = rebase::status(pr);
    if merge == rebase::Mergeability::Conflict {
        return Blocked(gate_error(
            Gate::Rebase,
            "Conflicts",
            "Rebased head has merge conflicts.",
        ));
    }
    // Only confirmed failure is decisive here. Defer a wait until we
    // have checked the independent draft, review and branch vetoes.
    let ci_wait = match HeadCi::read(pr) {
        HeadCi::Failed(rollup) => return Blocked(ci_failure(rollup)),
        HeadCi::Unverified | HeadCi::Unknown => Some(Unavailable(gate_error(
            Gate::Unknown,
            "CI unavailable",
            "Cannot verify checks for the rebased head.",
        ))),
        HeadCi::Absent if job["require_ci"] == true || ci::owns(string(&pr["url"])) => {
            Some(Unavailable(gate_error(
                Gate::Unknown,
                "CI unavailable",
                "Checks became unavailable for the rebased head. Refresh checks and confirm again.",
            )))
        }
        HeadCi::Pending(rollup) => Some(Pending(ci_failure(rollup))),
        HeadCi::Absent | HeadCi::Passed => None,
    };
    if let Err(reason) = review_veto(pr) {
        return Blocked(reason);
    }
    if merge == rebase::Mergeability::Behind {
        return Blocked(gate_error(
            Gate::Rebase,
            "Branch behind",
            "Rebased branch is behind its base.",
        ));
    }
    // Aggregate BLOCKED may just reflect required checks still running.
    if let Some(wait) = ci_wait {
        return wait;
    }
    if pr["mergeStateStatus"] == "BLOCKED" {
        return Blocked(gate_error(
            Gate::Protection,
            "GitHub blocked",
            "GitHub reports a blocked merge.",
        ));
    }
    if !pr["isDraft"].is_boolean()
        || !pr["reviewRequests"]["totalCount"].is_u64()
        || pr.get("reviewDecision").is_none()
        || !reviews["nodes"].is_array()
        || reviews["totalCount"].as_u64() != Some(list(&reviews["nodes"]).len() as u64)
        || list(&reviews["nodes"]).iter().any(|r| !yes(&r["state"]))
        || !yes(&pr["mergeable"])
        || !yes(&pr["mergeStateStatus"])
    {
        return Unavailable(failed(
            "GitHub evidence unavailable",
            "Incomplete checks for the rebased revision.",
        ));
    }
    if merge == rebase::Mergeability::Unknown {
        return Pending(gate_error(
            Gate::Unknown,
            "Mergeability unknown",
            "GitHub is calculating mergeability.",
        ));
    }
    if let Err(error) = ready(pr) {
        return Blocked(error);
    }
    if !clean_start(pr, &job["resolve_once"]["branch"]) {
        return Blocked(failed(
            "Rebase unverified",
            "Rebased revision no longer ready. Review again.",
        ));
    }
    Ready
}

enum HeadCi<'a> {
    Unverified,
    Absent,
    Unknown,
    Pending(&'a V),
    Failed(&'a V),
    Passed,
}

impl<'a> HeadCi<'a> {
    fn read(pr: &'a V) -> Self {
        let [node] = list(&pr["commits"]["nodes"]) else {
            return Self::Unverified;
        };
        let commit = &node["commit"];
        if !yes(&pr["headRefOid"]) || commit["oid"] != pr["headRefOid"] {
            return Self::Unverified;
        }
        let Some(rollup) = commit.get("statusCheckRollup") else {
            return Self::Unverified;
        };
        if rollup.is_null() {
            return Self::Absent;
        }
        match string(&rollup["state"]) {
            "FAILURE" | "ERROR" => Self::Failed(rollup),
            "PENDING" | "EXPECTED" => Self::Pending(rollup),
            "SUCCESS" => Self::Passed,
            _ => Self::Unknown,
        }
    }
}

// Even a pending or unrecognized rollup establishes that this head has CI.
pub(super) fn head_has_ci(pr: &V) -> bool {
    match HeadCi::read(pr) {
        HeadCi::Unverified | HeadCi::Absent => false,
        HeadCi::Unknown | HeadCi::Failed(_) | HeadCi::Pending(_) | HeadCi::Passed => true,
    }
}

pub(super) fn missing_required_ci(job: &V, pr: &V) -> bool {
    (yes(&job["resolution"]) || !job["auto"].is_null())
        && job["require_ci"] == true
        && pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"].is_null()
}

fn merge_ready(job: &V, pr: &V) -> App<()> {
    if remote(job) {
        return remote_ready(pr);
    }
    if !yes(&job["resolution"]) {
        if missing_required_ci(job, pr) {
            return Err(gate_error(
                Gate::Unknown,
                "CI unavailable",
                "Previously observed checks are missing.",
            ));
        }
        return ready(pr);
    }
    match rebased_gate(job, pr) {
        Checks::Ready => Ok(()),
        Checks::Blocked(e) | Checks::Pending(e) | Checks::Unavailable(e) => Err(e),
    }
}

pub(super) fn record_gate_failure(extra: &mut V, error: Error) {
    let reason = error
        .downcast_ref::<CheckFailure>()
        .map_or("GitHub blocked", |failure| failure.reason);
    extra["gate"] = json!(error
        .downcast_ref::<CheckFailure>()
        .map_or(Gate::Blocked, |f| f.gate));
    extra["failure_reason"] = json!(reason);
    extra["error"] = json!(error.to_string().chars().take(300).collect::<String>());
}

pub(super) fn ci(pr: &V) -> Option<&str> {
    let [record] = list(&pr["commits"]["nodes"]) else {
        return None;
    };
    let commit = &record["commit"];
    (commit["oid"] == pr["headRefOid"])
        .then(|| commit["statusCheckRollup"]["state"].as_str())
        .flatten()
}

// Only confirmed branch vetoes outrank a pending workflow. Starting a
// review and authorizing a merge each require their own positive evidence.
fn check_branch(pr: &V) -> App<()> {
    use rebase::Mergeability::*;
    match rebase::status(pr) {
        Conflict => Err(gate_error(
            Gate::Rebase,
            "Conflicts",
            "Resolve conflicts before merging.",
        )),
        Behind => Err(gate_error(
            Gate::Rebase,
            "Branch behind",
            "Update the branch before merging.",
        )),
        Unknown | Clear => Ok(()),
    }
}

// Shared by approved and attested dotfiles reviews at dispatch, worker
// startup and each trusted poll. Only independent vetoes can bypass Actions.
fn trusted_entry(pr: &V) -> App<()> {
    check_branch(pr)?;
    review_veto(pr)
}

// The caller has verified the revision. A false result only permits checking
// Actions and suites for reruns. Both paths still require ready() afterwards.
pub(super) fn trusted_rollup_pending(pr: &V) -> App<bool> {
    trusted_entry(pr)?;
    Ok(matches!(HeadCi::read(pr), HeadCi::Pending(_)))
}

pub(super) fn preflight(pr: &V) -> App<()> {
    if !ci::owns(string(&pr["url"])) {
        return ready(pr);
    }
    check_branch(pr)?;
    if rebase::status(pr) == rebase::Mergeability::Unknown {
        return Err(gate_error(
            Gate::Unknown,
            "Mergeability unknown",
            "Refresh GitHub checks.",
        ));
    }
    Ok(())
}

// Both a new approval and an attested continuation have pinned endpoints.
// An aggregate rollup cannot rule out a trusted rerun before the Actions read.
pub(super) fn verification_entry(job: &V, pr: &V) -> App<()> {
    if ci::owns(string(&job["url"])) {
        trusted_entry(pr)
    } else {
        merge_ready(job, pr)
    }
}

fn ci_failure(checks: &V) -> Error {
    let (gate, reason) = match string(&checks["state"]) {
        "PENDING" | "EXPECTED" => (Gate::Pending, "CI pending"),
        "FAILURE" => (Gate::CiFailed, "CI failed"),
        "ERROR" => (Gate::Error, "CI error"),
        _ => (Gate::Unknown, "CI unknown"),
    };
    gate_error(gate, reason, format!("GitHub checks: {}", checks["state"]))
}
pub(super) fn ready(pr: &V) -> App<()> {
    let [record] = list(&pr["commits"]["nodes"]) else {
        return Err(gate_error(
            Gate::Unknown,
            "Head unverified",
            "GitHub did not return a single head commit.",
        ));
    };
    let commit = &record["commit"];
    if commit["oid"] != pr["headRefOid"] {
        return Err(gate_error(
            Gate::Unknown,
            "CI head mismatch",
            "GitHub checks refer to another commit.",
        ));
    }
    let checks = commit
        .get("statusCheckRollup")
        .ok_or_else(|| gate_error(Gate::Unknown, "CI unknown", "GitHub check status missing."))?;
    // A partial poll can establish a wait, never readiness or an owner request.
    if !pr["isDraft"].is_boolean() {
        return Err(match string(&checks["state"]) {
            "PENDING" | "EXPECTED" => {
                gate_error(Gate::Pending, "CI pending", "Checks pending on this head.")
            }
            _ => gate_error(
                Gate::Unknown,
                "Draft status unknown",
                "GitHub draft status missing.",
            ),
        });
    }
    if pr["isDraft"] == true {
        return Err(failed(
            "Draft status blocked",
            "GitHub did not confirm a non-draft PR.",
        ));
    }
    let mergeability = rebase::status(pr);
    let blocker = match mergeability {
        rebase::Mergeability::Conflict => Some("Conflicts"),
        rebase::Mergeability::Behind => Some("Branch behind"),
        rebase::Mergeability::Clear | rebase::Mergeability::Unknown => None,
    };
    if let Some(reason) = blocker {
        return Err(gate_error(
            Gate::Rebase,
            reason,
            format!(
                "GitHub merge state: {} · mergeable: {}",
                pr["mergeStateStatus"], pr["mergeable"]
            ),
        ));
    }
    if checks.is_null() && ci::owns(string(&pr["url"])) {
        return Err(failed(
            "CI missing",
            "Dotfiles requires a successful CI rollup.",
        ));
    }
    if !checks.is_null() && checks["state"] != "SUCCESS" {
        return Err(ci_failure(checks));
    }
    let requests = pr["reviewRequests"]["totalCount"].as_u64().ok_or_else(|| {
        gate_error(
            Gate::Unknown,
            "Reviews unknown",
            "GitHub review requests missing.",
        )
    })?;
    if requests != 0 {
        return Err(gate_error(
            Gate::Approval,
            "Review pending",
            "GitHub review requests pending or unavailable.",
        ));
    }
    let reviews = &pr["latestReviews"];
    let nodes = reviews["nodes"]
        .as_array()
        .ok_or_else(|| gate_error(Gate::Unknown, "Reviews unknown", "GitHub reviews missing."))?;
    if reviews["totalCount"].as_u64() != Some(nodes.len() as u64) {
        return Err(gate_error(
            Gate::Unknown,
            "Reviews incomplete",
            "GitHub review list incomplete.",
        ));
    }
    for review in nodes {
        if !matches!(
            string(&review["state"]),
            "APPROVED" | "COMMENTED" | "DISMISSED"
        ) {
            return Err(gate_error(
                Gate::Approval,
                "Review blocked",
                format!("GitHub review: {}", review["state"]),
            ));
        }
    }
    let decision = pr.get("reviewDecision").ok_or_else(|| {
        gate_error(
            Gate::Unknown,
            "Review unknown",
            "GitHub review decision missing.",
        )
    })?;
    if !decision.is_null() && decision != "APPROVED" {
        return Err(gate_error(
            Gate::Approval,
            "Review blocked",
            format!("GitHub review decision: {decision}"),
        ));
    }
    // GraphQL can report a clean merge state while mergeable is still
    // unknown or already conflicting. Both observations must allow merging.
    let (gate, reason) = match string(&pr["mergeStateStatus"]) {
        "CLEAN"
            if mergeability == rebase::Mergeability::Clear
                && (!ci::owns(string(&pr["url"])) || pr["mergeable"] == "MERGEABLE") =>
        {
            return Ok(())
        }
        "BLOCKED" => (Gate::Protection, "GitHub blocked"),
        _ => (Gate::Unknown, "Mergeability unknown"),
    };
    Err(gate_error(
        gate,
        reason,
        format!(
            "GitHub merge state: {} · mergeable: {}",
            pr["mergeStateStatus"], pr["mergeable"]
        ),
    ))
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
        match ci::wait(job, extra) {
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
        verify_revision(job, extra)?
    };
    if extra["require_ci"] == true && !head_has_ci(&pr) {
        record_gate_failure(
            extra,
            gate_error(
                Gate::Unknown,
                "CI unavailable",
                "Previously observed checks are missing.",
            ),
        );
        return Ok(ReviewOutcome::MergeBlocked);
    }
    if let Err(reason) = merge_ready(job, &pr) {
        record_gate_failure(extra, reason);
        return Ok(ReviewOutcome::MergeBlocked);
    }
    let (owner, repo, n) = coordinates(&url)?;
    update(job, Progress::Submit)?;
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
            &format!("sha={}", field(merge_target(job), "head")?),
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
    extra["scan_merge"] = json!(true);
    Ok(ReviewOutcome::Merged)
}

#[test]
fn stack_discovery_requires_complete_branch_evidence() {
    let parent = json!({"url":"https://github.com/example/project/pull/2","headRefName":"topic",
        "isCrossRepository":false,"state":"OPEN","headRefOid":"a".repeat(40),
        "baseRefOid":"b".repeat(40),"baseRefName":"main"});
    let mut child = json!({"url":"https://github.com/Example/Project/pull/3","baseRefName":"topic",
        "baseRef":{"name":"topic","repository":{"defaultBranchRef":{"name":"main"}},
            "open":{"nodes":[],"pageInfo":{"hasNextPage":false}},"recent":{"nodes":[]}}});
    assert!(stack_parent(&child).unwrap().is_none());
    let mut closed = parent.clone();
    closed["state"] = json!("MERGED");
    child["baseRef"]["recent"]["nodes"] = json!([closed]);
    assert_eq!(stack_parent(&child).unwrap(), Some(&closed));
    child["baseRef"]["repository"]["defaultBranchRef"]["name"] = json!("topic");
    assert!(stack_parent(&child).unwrap().is_none());
    // Open, ambiguous, and truncated outgoing PRs are irrelevant at the root.
    for nodes in [json!([parent]), json!([parent, parent]), V::Null] {
        child["baseRef"]["open"]["nodes"] = nodes;
        assert!(stack_parent(&child).unwrap().is_none());
    }
    child["baseRef"]["open"]["pageInfo"]["hasNextPage"] = json!(true);
    assert!(stack_parent(&child).unwrap().is_none());
    child["baseRef"]["name"] = json!("other");
    assert!(stack_parent(&child).is_err());
    child["baseRef"]["name"] = json!("topic");
    child["baseRef"]["repository"]["defaultBranchRef"] = V::Null;
    assert!(stack_parent(&child).is_err());
    child["baseRef"]["repository"]["defaultBranchRef"]["name"] = json!("main");
    child["baseRef"]["open"]["pageInfo"]["hasNextPage"] = json!(false);
    child["baseRef"]["open"]["nodes"] = json!([parent]);
    assert_eq!(stack_parent(&child).unwrap(), Some(&parent));
    for change in [
        json!({"url":"https://github.com/example/other/pull/2"}),
        json!({"headRefName":"another"}),
        json!({"headRefOid":null}),
        json!({"baseRefOid":null}),
    ] {
        let mut bad = child.clone();
        extend(&mut bad["baseRef"]["open"]["nodes"][0], change);
        assert!(stack_parent(&bad).is_err());
    }
    child["baseRef"]["open"]["pageInfo"]["hasNextPage"] = json!(true);
    assert!(stack_parent(&child).is_err());
    remove(&mut child, "baseRef");
    assert!(stack_parent(&child).is_err());
}

#[test]
fn rebased_signals_have_one_precedence_at_poll_and_merge() {
    let job =
        json!({"resolution":{"head":"a"},"require_ci":true,"resolve_once":{"branch":"feature"}});
    let clean = json!({"commits":{"nodes":[{"commit":{"oid":"a","statusCheckRollup":{"state":"SUCCESS"}}}]},
        "reviewRequests":{"totalCount":0},"headRefOid":"a","isDraft":false,"mergeStateStatus":"CLEAN",
        "latestReviews":{"nodes":[],"totalCount":0},"reviewDecision":null,"baseRefName":"main",
        "headRefName":"feature","isCrossRepository":false,"mergeable":"MERGEABLE"});
    assert!(matches!(rebased_gate(&job, &clean), Checks::Ready));
    assert!(merge_ready(&job, &clean).is_ok());
    for (mergeable, status, veto) in [
        ("MERGEABLE", "CLEAN", false),
        ("MERGEABLE", "BLOCKED", false),
        ("MERGEABLE", "UNKNOWN", false),
        ("UNKNOWN", "CLEAN", false),
        ("UNKNOWN", "UNKNOWN", false),
        ("CONFLICTING", "UNKNOWN", true),
        ("UNKNOWN", "DIRTY", true),
        ("UNKNOWN", "BEHIND", true),
    ] {
        for state in ["PENDING", "EXPECTED", "SUCCESS", "FAILURE", "missing"] {
            let mut pr = clean.clone();
            pr["url"] = json!("https://github.com/howinator/dotfiles/pull/3");
            pr["mergeable"] = json!(mergeable);
            pr["mergeStateStatus"] = json!(status);
            pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = if state == "missing" {
                V::Null
            } else {
                json!({"state":state})
            };
            let uncertain = mergeable == "UNKNOWN" || status == "UNKNOWN";
            let pending = matches!(state, "PENDING" | "EXPECTED");
            let green = mergeable == "MERGEABLE" && status == "CLEAN" && state == "SUCCESS";
            assert_eq!(preflight(&pr).is_err(), veto || uncertain);
            let ordinary = json!({"url":pr["url"]});
            assert_eq!(verification_entry(&ordinary, &pr).is_err(), veto);
            // A non-pending rollup still needs the Actions lookup. The
            // parked daemon has only the rollup and cannot authorize a PUT.
            if veto {
                assert!(trusted_rollup_pending(&pr).is_err());
            } else {
                assert_eq!(trusted_rollup_pending(&pr).unwrap(), pending);
            }
            let mut trusted = job.clone();
            trusted["url"] = pr["url"].clone();
            assert_eq!(verification_entry(&trusted, &pr).is_err(), veto);
            let dispatch = parked_gate(&trusted, &pr);
            if veto {
                assert!(matches!(dispatch, Checks::Blocked(_)));
            } else if state == "missing" {
                assert!(matches!(dispatch, Checks::Unavailable(_)));
            } else if pending {
                assert!(matches!(dispatch, Checks::Pending(_)));
            } else {
                assert!(matches!(dispatch, Checks::Ready));
            }
            assert_eq!(merge_ready(&trusted, &pr).is_ok(), green);
            let parked = parked_gate(&job, &pr);
            if veto || state == "FAILURE" || (state == "SUCCESS" && status == "BLOCKED") {
                assert!(matches!(parked, Checks::Blocked(_)));
            } else if state == "missing" {
                assert!(matches!(parked, Checks::Unavailable(_)));
            } else if green {
                assert!(matches!(parked, Checks::Ready));
            } else {
                assert!(matches!(parked, Checks::Pending(_)));
            }
            assert_eq!(ready(&pr).is_ok(), green);
            assert_eq!(merge_ready(&job, &pr).is_ok(), green);
        }
    }
    for (change, reason) in [
        (json!({"isDraft":true}), "Draft status blocked"),
        (
            json!({"reviewDecision":"CHANGES_REQUESTED"}),
            "Review blocked",
        ),
        (
            json!({"reviewDecision":"REVIEW_REQUIRED"}),
            "Review blocked",
        ),
        (json!({"reviewRequests":{"totalCount":1}}), "Review pending"),
        (json!({"mergeStateStatus":"BEHIND"}), "Branch behind"),
        (json!({"mergeStateStatus":"BLOCKED"}), "GitHub blocked"),
        (json!({"mergeable":"CONFLICTING"}), "Conflicts"),
    ] {
        for state in ["PENDING", "EXPECTED", "SUCCESS", "missing"] {
            let mut pr = clean.clone();
            pr["mergeable"] = json!("UNKNOWN");
            pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = if state == "missing" {
                V::Null
            } else {
                json!({"state":state})
            };
            if state == "missing" {
                assert!(matches!(rebased_gate(&job, &pr), Checks::Unavailable(_)));
            } else {
                assert!(matches!(rebased_gate(&job, &pr), Checks::Pending(_)));
            }
            extend(&mut pr, change.clone());
            if change["mergeStateStatus"] != "BLOCKED" {
                let mut trusted = job.clone();
                trusted["url"] = json!("https://github.com/howinator/dotfiles/pull/3");
                assert!(matches!(parked_gate(&trusted, &pr), Checks::Blocked(_)));
                assert!(verification_entry(&trusted, &pr).is_err());
                assert!(trusted_rollup_pending(&pr).is_err());
            }
            if change["mergeStateStatus"] == "BLOCKED" && state != "SUCCESS" {
                if state == "missing" {
                    assert!(matches!(rebased_gate(&job, &pr), Checks::Unavailable(_)));
                } else {
                    assert!(matches!(rebased_gate(&job, &pr), Checks::Pending(_)));
                }
                assert!(merge_ready(&job, &pr).is_err());
                continue;
            }
            let Checks::Blocked(error) = rebased_gate(&job, &pr) else {
                panic!("{pr}")
            };
            for failure in [error, merge_ready(&job, &pr).unwrap_err()] {
                assert_eq!(
                    failure.downcast_ref::<CheckFailure>().unwrap().reason,
                    reason,
                    "{pr}"
                );
            }
        }
    }
    for commit in [
        json!({"oid":"a"}),
        json!({"oid":"a","statusCheckRollup":{"state":"UNKNOWN"}}),
        json!({"oid":"b","statusCheckRollup":{"state":"SUCCESS"}}),
    ] {
        let mut pr = clean.clone();
        pr["mergeStateStatus"] = json!("BLOCKED");
        pr["commits"]["nodes"][0]["commit"] = commit;
        assert!(matches!(rebased_gate(&job, &pr), Checks::Unavailable(_)));
        assert!(merge_ready(&job, &pr).is_err());
    }
    let mut wrong = clean;
    wrong["commits"]["nodes"][0]["commit"] =
        json!({"oid":"b","statusCheckRollup":{"state":"FAILURE"}});
    assert!(matches!(rebased_gate(&job, &wrong), Checks::Unavailable(_)));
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
