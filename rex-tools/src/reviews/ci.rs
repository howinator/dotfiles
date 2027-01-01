//! Dotfiles policy. Only GitHub's Actions API supplies test evidence.
//! No workflow names, URLs or commands are taken from a review report.
use super::*;

pub(super) fn owns(url: &str) -> bool {
    github::coordinates(url).is_ok_and(|(owner, repo, _)| {
        owner.eq_ignore_ascii_case("howinator") && repo.eq_ignore_ascii_case("dotfiles")
    })
}

pub(super) fn green(pr: &V) -> bool {
    pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] == "SUCCESS"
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

type Attempt = (u64, u64);

fn attempts(head: &str, number: &str) -> App<Vec<Attempt>> {
    let response = api(&format!(
        "actions/runs?head_sha={head}&event=pull_request&per_page=100"
    ))?;
    let runs = complete(&response, "workflow_runs")?;
    WORKFLOWS
        .iter()
        .map(|workflow| {
            let run = runs
                .iter()
                .filter(|r| r["workflow_id"] == workflow.id)
                .max_by_key(|r| r["run_number"].as_u64().unwrap_or(u64::MAX))
                .ok_or_else(incomplete)?;
            let [pr] = list(&run["pull_requests"]) else {
                return Err(incomplete());
            };
            if pr["number"]
                .as_u64()
                .is_none_or(|n| n.to_string() != number)
                || run["path"] != workflow.path
                || run["event"] != "pull_request"
                || run["repository"]["id"] != 249089403
                || run["head_sha"] != head
                || run["run_number"].as_u64().is_none()
                || !success(run)
            {
                return Err(incomplete());
            }
            Ok((
                run["id"]
                    .as_u64()
                    .filter(|n| *n > 0)
                    .ok_or_else(incomplete)?,
                run["run_attempt"]
                    .as_u64()
                    .filter(|n| *n > 0)
                    .ok_or_else(incomplete)?,
            ))
        })
        .collect()
}

fn verify_jobs(
    workflow: &Workflow,
    jobs: &V,
    (run, attempt): Attempt,
    head: &str,
    marker: &str,
) -> App<()> {
    let rows = complete(jobs, "jobs")?;
    if rows.len() != workflow.jobs.len() {
        return Err(incomplete());
    }
    for &(name, test) in workflow.jobs {
        let job = rows
            .iter()
            .find(|j| j["name"] == name)
            .ok_or_else(incomplete)?;
        if job["run_id"] != run
            || job["run_attempt"] != attempt
            || job["head_sha"] != head
            || !success(job)
        {
            return Err(incomplete());
        }
        for required in [marker, test] {
            let mut matches = list(&job["steps"]).iter().filter(|s| s["name"] == required);
            if !matches.next().is_some_and(success) || matches.next().is_some() {
                return Err(incomplete());
            }
        }
    }
    Ok(())
}

pub(super) fn tested_merge(pr: &V) -> App<&str> {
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

fn evidence(job: &V, merge: &str) -> App<()> {
    let head = field(job, "head")?;
    let (_, _, number) = github::coordinates(field(job, "url")?)?;
    // A historical run's nested PR object can point at today's branch tips.
    // Check the event's immutable GitHub test merge and both its parents.
    let marker = format!("Rex PR {number} merge {merge}");
    let selected = attempts(head, number)?;
    for (workflow, &(run, attempt)) in WORKFLOWS.iter().zip(&selected) {
        let source = api(&format!("contents/{}?ref={merge}", workflow.path))?;
        if source["type"] != "file" || source["sha"] != workflow.blob {
            return Err(failed(
                "CI workflow changed",
                "Review and update trusted workflow pins before merging.",
            ));
        }
        let jobs = api(&format!(
            "actions/runs/{run}/attempts/{attempt}/jobs?per_page=100"
        ))?;
        verify_jobs(workflow, &jobs, (run, attempt), head, &marker)?;
    }
    if attempts(head, number)? != selected {
        return Err(incomplete());
    }
    Ok(())
}

pub(super) fn wait(job: &mut V) -> App<String> {
    let merge = loop {
        let pr = github::verify(job)?;
        let state = &pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"];
        if !matches!(string(state), "PENDING" | "EXPECTED") {
            github::ready(&pr)?;
            if !green(&pr) {
                return Err(incomplete());
            }
            break tested_merge(&pr)?.to_owned();
        }
        if job["timer"]["stage"] != "ciwait" {
            timing::enter(job, Stage::CiWait, json!({"phase":"Waiting for CI"}))?;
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
    };
    timing::enter(job, Stage::Github, json!({"phase":"Checking trusted CI"}))?;
    evidence(job, &merge)?;
    Ok(merge)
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
        let valid = |rows: &V| verify_jobs(workflow, rows, (1, 2), "head", "marker").is_ok();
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
