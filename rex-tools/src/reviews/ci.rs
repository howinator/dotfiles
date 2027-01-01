//! Dotfiles policy. Only GitHub's Actions API supplies test evidence.
//! No workflow names, URLs or commands are taken from a review report.
use super::*;
use std::task::Poll;

pub(super) fn owns(url: &str) -> bool {
    github::coordinates(url).is_ok_and(|(owner, repo, _)| {
        owner.eq_ignore_ascii_case("howinator") && repo.eq_ignore_ascii_case("dotfiles")
    })
}

struct Workflow {
    id: u64,
    path: &'static str,
    blob: &'static str,
    jobs: &'static [(&'static str, &'static str)],
}

// Updating the test workflow requires reviewing and updating the pin.
// Check the actual test steps too. Some unrelated matrix steps are skipped.
const WORKFLOWS: [Workflow; 2] = [
    Workflow {
        id: 475417572,
        path: ".github/workflows/ci.yml",
        blob: "5818bc291ec1dc90bd4b32a5d521f7d95528073f",
        jobs: &[
            ("check", "Run bash .github/check"),
            ("projects", "Run tests/rex-suite \"projects\""),
            ("contracts", "Run tests/rex-suite \"contracts\""),
            ("macos", "Run bash .github/macos"),
        ],
    },
    Workflow {
        id: 112433017,
        path: ".github/workflows/semgrep.yml",
        blob: "fe3b6d7fec4d742bc881bcee7489fc52239c59ee",
        jobs: &[(
            "semgrep/ci",
            "Run semgrep scan --metrics off --config p/default --severity ERROR --error",
        )],
    },
];

fn api(path: &str) -> App<V> {
    let output = support::run(
        "gh",
        &[
            "api",
            "--hostname",
            "github.com",
            &format!("repos/howinator/dotfiles/{path}"),
        ],
    )?;
    Ok(serde_json::from_str(&output)?)
}

fn incomplete() -> Error {
    failed("CI unverified", "Missing, stale or incomplete dotfiles CI evidence. Check the PR workflow revision and rerun all jobs.")
}

fn complete<'a>(response: &'a V, key: &str) -> App<&'a [V]> {
    let rows = response[key].as_array().ok_or_else(incomplete)?;
    if response["total_count"] != rows.len() {
        return Err(incomplete());
    }
    Ok(rows)
}

fn success(row: &V) -> bool {
    row["status"] == "completed" && row["conclusion"] == "success"
}

#[derive(Clone, Copy, PartialEq)]
struct Attempt {
    run: u64,
    number: u64,
    failed: bool,
}

enum Runs {
    Passed(Vec<Attempt>),
    Failed(Vec<Attempt>),
}

fn select(response: &V, head: &str, number: &str) -> App<Poll<Runs>> {
    let runs = complete(response, "workflow_runs")?;
    let number = number.parse::<u64>()?;
    let mut selected = Vec::new();
    let mut pending = false;

    for workflow in &WORKFLOWS {
        // A single head can back several PRs. A newer run on another PR
        // says nothing about this PR, including whether it is still pending.
        let mut latest = None;
        for run in runs {
            if run["workflow_id"] != workflow.id
                || run["path"] != workflow.path
                || run["event"] != "pull_request"
                || run["repository"]["id"] != 249089403
                || run["head_sha"] != head
                || !matches!(list(&run["pull_requests"]), [pr] if pr["number"] == number)
            {
                continue;
            }
            let order = (
                positive(&run["run_number"])?,
                positive(&run["run_attempt"])?,
            );
            if latest.is_none_or(|(n, _)| order > n) {
                latest = Some((order, run));
            }
        }
        let Some(((_, attempt), run)) = latest else {
            continue;
        };
        let id = positive(&run["id"])?;
        if matches!(
            string(&run["status"]),
            "requested" | "queued" | "waiting" | "pending" | "in_progress"
        ) && run.get("conclusion") == Some(&V::Null)
        {
            pending = true;
        } else if success(run) || failure(run) {
            selected.push(Attempt {
                run: id,
                number: attempt,
                failed: failure(run),
            });
        }
    }
    // A missing or failed sibling cannot authorize a merge. Let a matching
    // rerun settle before diagnosing the complete set of workflows.
    if pending {
        Ok(Poll::Pending)
    } else if selected.len() != WORKFLOWS.len() {
        Err(incomplete())
    } else if selected.iter().any(|a| a.failed) {
        Ok(Poll::Ready(Runs::Failed(selected)))
    } else {
        Ok(Poll::Ready(Runs::Passed(selected)))
    }
}

fn positive(value: &V) -> App<u64> {
    value.as_u64().filter(|n| *n > 0).ok_or_else(incomplete)
}

fn failure(row: &V) -> bool {
    row["status"] == "completed" && row["conclusion"] == "failure"
}

fn verify_jobs(
    workflow: &Workflow,
    jobs: &V,
    attempt: Attempt,
    head: &str,
    marker: &str,
) -> App<()> {
    let rows = complete(jobs, "jobs")?;
    if rows.len() != workflow.jobs.len() {
        return Err(incomplete());
    }
    let mut failed_test = false;
    for &(name, test) in workflow.jobs {
        let job = rows
            .iter()
            .find(|j| j["name"] == name)
            .ok_or_else(incomplete)?;
        if job["run_id"] != attempt.run
            || job["run_attempt"] != attempt.number
            || job["head_sha"] != head
        {
            return Err(incomplete());
        }
        // The marker must have run successfully even when the test failed.
        // Setup failures, skipped tests and partial reruns prove no defect.
        let step = |required: &str| {
            let mut matches = list(&job["steps"]).iter().filter(|s| s["name"] == required);
            let only = matches.next().ok_or_else(incomplete)?;
            if matches.next().is_some() {
                return Err(incomplete());
            }
            Ok(only)
        };
        if !success(step(marker)?) {
            return Err(incomplete());
        }
        let check = step(test)?;
        if failure(job) && failure(check) {
            failed_test = true;
        } else if !success(job) || !success(check) {
            return Err(incomplete());
        }
    }
    if failed_test != attempt.failed {
        return Err(incomplete());
    }
    Ok(())
}

fn tested_merge(pr: &V) -> App<&str> {
    let merge = &pr["potentialMergeCommit"];
    let parents = &merge["parents"];
    let sha = string(&merge["oid"]);
    if !github::oid(sha)
        || parents["totalCount"] != 2
        || parents["nodes"] != json!([{"oid":pr["baseRefOid"]},{"oid":pr["headRefOid"]}])
    {
        return Err(incomplete());
    }
    Ok(sha)
}

#[derive(PartialEq)]
struct Evidence {
    merge: String,
    selected: Vec<Attempt>,
}

// Pair each PR refresh with a subsequent Actions read. A rerun can leave
// the previous rollup visible, including FAILURE or a missing rollup.
fn snapshot(job: &V, pr: &V) -> App<Poll<Evidence>> {
    if github::trusted_rollup_pending(pr)? {
        return Ok(Poll::Pending);
    }
    let selected = match current_runs(job)? {
        Poll::Pending => return Ok(Poll::Pending),
        Poll::Ready(Runs::Failed(selected)) => {
            if github::ci(pr) == Some("FAILURE") {
                if verify_failure(job, pr, selected).is_err() {
                    return unconfirmed(job);
                }
                github::ready(pr)?;
            }
            return Err(incomplete());
        }
        Poll::Ready(Runs::Passed(selected)) => selected,
    };
    if github::ci(pr) == Some("FAILURE") {
        return unconfirmed(job);
    }
    github::ready(pr)?;
    let merge = tested_merge(pr)?.to_owned();
    Ok(Poll::Ready(Evidence { merge, selected }))
}

fn current_runs(job: &V) -> App<Poll<Runs>> {
    let (_, _, number) = github::coordinates(field(job, "url")?)?;
    let head = field(merge_target(job), "head")?;
    let response = api(&format!(
        "actions/runs?head_sha={head}&event=pull_request&per_page=100"
    ))?;
    select(&response, head, number)
}

// A preflight snapshot cannot resolve contradictory Actions evidence.
// Keep the approved Auto worker polling under its original grant. Only
// one-shot M hands an inconclusive failure off to the feedback watcher.
fn unconfirmed(job: &V) -> App<Poll<Evidence>> {
    match machine::Mode::read(job)? {
        machine::Mode::Auto => Ok(Poll::Pending),
        machine::Mode::Once => Err(gate_error(
            Gate::Pending,
            "CI pending",
            "Awaiting Actions evidence for the current test merge.",
        )),
        machine::Mode::Review | machine::Mode::RemoteOnly => Err(incomplete()),
    }
}

fn red_revision(job: &V, pr: &V) -> bool {
    let target = merge_target(job);
    pr["state"] == "OPEN"
        && pr["isDraft"] == false
        && github::revision(pr) == (&target["head"], &target["base"], &target["base_oid"])
        && github::ci(pr) == Some("FAILURE")
}

// A head can have terminal runs from several bases. Require the same
// workflow pins, job identities and test-merge markers as a passing run.
// Recheck both the endpoints and attempt set after the slow job reads.
fn verify_failure(job: &V, pr: &V, selected: Vec<Attempt>) -> App<()> {
    let evidence = Evidence {
        merge: tested_merge(pr)?.to_owned(),
        selected,
    };
    verify_jobs_for_merge(job, &evidence)?;
    let live = github::observe(job)?;
    if !red_revision(job, &live)
        || tested_merge(&live)? != evidence.merge
        || !matches!(current_runs(job)?, Poll::Ready(Runs::Failed(latest)) if latest == evidence.selected)
    {
        return Err(incomplete());
    }
    Ok(())
}

pub(super) fn confirmed_failure(job: &V, pr: &V) -> bool {
    if !red_revision(job, pr) {
        return false;
    }
    if !owns(string(&job["url"])) {
        return true;
    }
    let Ok(Poll::Ready(Runs::Failed(selected))) = current_runs(job) else {
        return false;
    };
    // Batched daemon observations omit the potential merge commit.
    if pr.get("potentialMergeCommit").is_none() {
        return github::observe(job).is_ok_and(|live| {
            red_revision(job, &live) && verify_failure(job, &live, selected).is_ok()
        });
    }
    verify_failure(job, pr, selected).is_ok()
}

fn verify_jobs_for_merge(job: &V, evidence: &Evidence) -> App<()> {
    let head = field(merge_target(job), "head")?;
    let (_, _, number) = github::coordinates(field(job, "url")?)?;
    let Evidence { merge, selected } = evidence;
    let marker = format!("Rex PR {number} merge {merge}");
    for (workflow, &attempt) in WORKFLOWS.iter().zip(selected) {
        let source = api(&format!("contents/{}?ref={merge}", workflow.path))?;
        if source["type"] != "file" || source["sha"] != workflow.blob {
            return Err(failed(
                "CI workflow changed",
                "Review and update trusted workflow pins before merging.",
            ));
        }
        let jobs = api(&format!(
            "actions/runs/{}/attempts/{}/jobs?per_page=100",
            attempt.run, attempt.number
        ))?;
        verify_jobs(workflow, &jobs, attempt, head, &marker)?;
    }
    Ok(())
}

// Re-read the PR and the selected attempts together after the last REST
// request. GitHub's merge PUT can independently pin only the head SHA.
fn submission(job: &V, tested: &Evidence, extra: &mut V) -> App<Poll<V>> {
    let pr = github::submission(job, extra)?;
    if github::trusted_rollup_pending(&pr)? {
        return Ok(Poll::Pending);
    }
    let commit = &pr["commits"]["nodes"][0]["commit"];
    let suites = &commit["checkSuites"];
    let rows = suites["nodes"].as_array().ok_or_else(incomplete)?;
    if suites["totalCount"] != rows.len() {
        return Err(incomplete());
    }
    for &Attempt {
        run: id,
        number: attempt,
        ..
    } in &tested.selected
    {
        let mut matching = rows.iter().filter(|s| s["workflowRun"]["databaseId"] == id);
        let suite = matching.next().ok_or_else(incomplete)?;
        if matching.next().is_some() {
            return Err(incomplete());
        }
        let current = positive(&suite["workflowRun"]["runAttempt"])?;
        if current >= attempt
            && matches!(
                string(&suite["status"]),
                "REQUESTED" | "QUEUED" | "WAITING" | "PENDING" | "IN_PROGRESS"
            )
            && suite.get("conclusion") == Some(&V::Null)
        {
            return Ok(Poll::Pending);
        }
        if current != attempt || suite["status"] != "COMPLETED" || suite["conclusion"] != "SUCCESS"
        {
            return Err(incomplete());
        }
    }
    if github::ci(&pr) == Some("FAILURE") {
        // The suites above passed. Reconcile a contradicting rollup
        // against the next Actions snapshot before diagnosing a failure.
        return Ok(Poll::Pending);
    }
    github::ready(&pr)?;
    if tested_merge(&pr)? != tested.merge {
        return Err(incomplete());
    }
    Ok(Poll::Ready(pr))
}

pub(super) fn wait(job: &mut V, extra: &mut V) -> App<V> {
    loop {
        // Approval or a previous poll may have observed temporary uncertainty.
        remove(extra, "merge_block");
        let pr = github::verify_revision(job, extra)?;
        timing::enter(job, Stage::Github, Some("Checking trusted CI".into()))?;
        if let Poll::Ready(tested) = snapshot(job, &pr)? {
            verify_jobs_for_merge(job, &tested)?;
            live(job)?;
            let current = github::verify_revision(job, extra)?;
            if let Poll::Ready(latest) = snapshot(job, &current)? {
                if latest != tested {
                    return Err(incomplete());
                }
                if let Poll::Ready(pr) = submission(job, &tested, extra)? {
                    return Ok(pr);
                }
            }
        }
        pause(job)?;
    }
}

fn pause(job: &mut V) -> App<()> {
    if job["timer"]["stage"] != "ciwait" {
        timing::enter(job, Stage::CiWait, Some("Waiting for CI".into()))?;
    }
    // Maintain the original grant and deadline. Cancellation invalidates
    // the exact job even while the next GitHub poll is still pending.
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let data = db::data()?;
        let p = &data[field(job, "project")?];
        if p["reviews"][field(job, "id")?] != *job {
            return Err("Review cancelled".into());
        }
        verify_lead(p, job)?;
    }
    Ok(())
}

#[test]
fn jobs_require_exact_attempt_revision_and_successful_steps() {
    for workflow in &WORKFLOWS {
        let jobs = workflow
            .jobs
            .iter()
            .map(|(name, test)| {
                json!({
                    "name":name, "run_id":1, "run_attempt":2, "head_sha":"head",
                    "status":"completed", "conclusion":"success", "steps":[
                        {"name":"marker","status":"completed","conclusion":"success"},
                        {"name":test,"status":"completed","conclusion":"success"}
                    ]
                })
            })
            .collect::<Vec<_>>();
        let all = json!({"total_count":jobs.len(),"jobs":jobs});
        let check = |rows: &V, failed| {
            verify_jobs(
                workflow,
                rows,
                Attempt {
                    run: 1,
                    number: 2,
                    failed,
                },
                "head",
                "marker",
            )
            .is_ok()
        };
        let valid = |rows: &V| check(rows, false);
        let mut red = all.clone();
        red["jobs"][0]["conclusion"] = json!("failure");
        red["jobs"][0]["steps"][1]["conclusion"] = json!("failure");
        assert!(check(&red, true));
        assert!(!valid(&red));
        assert!(!check(&all, true));
        for (key, value) in [
            ("run_id", json!(3)),
            ("run_attempt", json!(1)),
            ("head_sha", json!("other")),
            ("steps", json!([])),
        ] {
            let mut wrong = red.clone();
            wrong["jobs"][0][key] = value;
            assert!(!check(&wrong, true));
        }
        for (index, key, value) in [
            (0, "name", "old merge"),
            (0, "conclusion", "failure"),
            (1, "conclusion", "skipped"),
            (1, "status", "in_progress"),
        ] {
            let mut wrong = red.clone();
            wrong["jobs"][0]["steps"][index][key] = json!(value);
            assert!(!check(&wrong, true));
        }
        assert!(valid(&all));
        for (key, value) in [
            ("name", json!("unrelated")),
            ("head_sha", json!("old")),
            ("run_id", json!(3)),
            ("run_attempt", json!(1)),
            ("status", json!("queued")),
            ("conclusion", V::Null),
            ("conclusion", json!("skipped")),
            ("conclusion", json!("failure")),
            ("steps", json!([])),
        ] {
            let mut changed = all.clone();
            changed["jobs"][0][key] = value;
            assert!(!valid(&changed), "{key}");
        }
        let mut partial = all.clone();
        partial["jobs"].as_array_mut().unwrap().pop();
        assert!(!valid(&partial));
        partial["total_count"] = json!(jobs.len() - 1);
        assert!(!valid(&partial));
    }
}

#[test]
fn only_latest_matching_attempt_can_wait_or_authorize() {
    let runs = WORKFLOWS.iter().map(|w| json!({
        "workflow_id":w.id,"path":w.path,"event":"pull_request","repository":{"id":249089403},
        "pull_requests":[{"number":3}],"head_sha":"head","id":w.id,"run_number":4,
        "run_attempt":1,"status":"completed","conclusion":"success"
    })).collect::<Vec<_>>();
    let choose = |extra: V| {
        select(
            &json!({"total_count":3,"workflow_runs":[runs[0],runs[1],extra]}),
            "head",
            "3",
        )
    };
    let mut newer = runs[0].clone();
    extend(
        &mut newer,
        json!({"run_number":5,"id":17,"status":"queued","conclusion":null}),
    );
    assert!(choose(newer.clone()).unwrap().is_pending());
    for sibling in [V::Null, json!("failure")] {
        let mut rows = vec![newer.clone()];
        if !sibling.is_null() {
            let mut failed = runs[1].clone();
            failed["conclusion"] = sibling;
            rows.push(failed);
        }
        let check = |rows: &[V]| {
            select(
                &json!({"total_count":rows.len(),"workflow_runs":rows}),
                "head",
                "3",
            )
        };
        assert!(check(&rows).unwrap().is_pending());
        rows[0] = runs[0].clone();
        if rows.len() == 1 {
            assert!(check(&rows).is_err());
        } else {
            assert!(matches!(check(&rows), Ok(Poll::Ready(Runs::Failed(_)))));
        }
    }
    for (key, value) in [
        ("workflow_id", json!(1)),
        ("path", json!("other")),
        ("repository", json!({"id":4})),
        ("event", json!("push")),
        ("head_sha", json!("old")),
        ("pull_requests", json!([{"number":4}])),
        ("run_number", json!(3)),
    ] {
        let mut other = newer.clone();
        other[key] = value;
        assert!(choose(other).unwrap().is_ready(), "{key}");
    }
    for (key, value) in [
        ("status", json!("completed")),
        ("status", json!("unknown")),
        ("run_attempt", V::Null),
        ("id", json!(0)),
        ("conclusion", json!("success")),
    ] {
        let mut broken = newer.clone();
        broken[key] = value;
        assert!(choose(broken).is_err(), "{key}");
    }
    extend(
        &mut newer,
        json!({"status":"completed","conclusion":"failure"}),
    );
    assert!(matches!(
        choose(newer.clone()),
        Ok(Poll::Ready(Runs::Failed(_)))
    ));
    newer["conclusion"] = json!("success");
    assert!(
        matches!(choose(newer), Ok(Poll::Ready(Runs::Passed(ids))) if ids[0].run == 17 && ids[0].number == 1)
    );
}
