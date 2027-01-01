//! Durable daemon transitions. Only the ordinary review worker can create
//! an owner wait. No transition here can invoke the reviewer or submit a merge.
use super::*;
use ReviewPhase::*;

pub(crate) fn occupies_slot(j: &V) -> bool {
    match phase(j) {
        Some(Queued | Remote | Configured | Starting | Reviewing | Verifying | Merging) => true,
        Some(WaitingForOwner | WaitingForChecks | ReadyToVerify) | None => false,
    }
}

pub(crate) fn parked(j: &V) -> bool {
    matches!(
        phase(j),
        Some(WaitingForOwner | WaitingForChecks | ReadyToVerify)
    )
}

// An auto series atomically exchanges its waiting reservation for a queued
// job. Queued jobs use their reservations first, even after a restart with
// more jobs than the current limit. Parked continuations use only free slots.
pub(super) struct Slots {
    reserved: usize,
    queued: usize,
}

impl Slots {
    pub(super) fn count(p: &V) -> Self {
        let mut slots = Self {
            reserved: 0,
            queued: 0,
        };
        for job in jobs(p) {
            if queued(job) {
                slots.queued += 1;
            } else if occupies_slot(job) || auto::waiting(job) {
                slots.reserved += 1;
            }
        }
        slots
    }

    fn worker_capacity(&self) -> usize {
        MAX_ACTIVE_REVIEWS.saturating_sub(self.reserved)
    }

    pub(super) fn free(&self) -> usize {
        self.worker_capacity().saturating_sub(self.queued)
    }
}

fn dispatch_plan(p: &V) -> impl Iterator<Item = &V> {
    let slots = Slots::count(p);
    jobs(p)
        .filter(|j| queued(j))
        .take(slots.worker_capacity())
        .chain(
            jobs(p)
                .filter(|j| phase(j) == Some(ReadyToVerify))
                .take(slots.free()),
        )
}

pub(crate) fn dispatchable(p: &V) -> bool {
    dispatch_plan(p).next().is_some()
}

pub(crate) fn claim(p: &mut V, pid: &str) -> App<Vec<(String, V)>> {
    recover(p)?;
    let mut claimed = vec![];
    let keys = dispatch_plan(p)
        .map(|j| string(&j["id"]).to_owned())
        .collect::<Vec<_>>();
    for key in keys {
        let snapshot = &p["reviews"][&key];
        if phase(snapshot) == Some(ReadyToVerify) && validate(p, snapshot).is_err() {
            finish(
                p,
                &key,
                Event::Complete(ReviewOutcome::Failed),
                json!({"gate":Gate::Blocked,"failure_reason":"Rebase invalidated","error":"Owner or grant changed. Request fresh review."}),
            )?;
            continue;
        }
        let j = &mut p["reviews"][&key];
        if j["project"] != pid || j["id"] != key {
            return Err("Invalid queued review".into());
        }
        let label = if phase(j) == Some(ReadyToVerify) {
            "Checking resolved revision"
        } else {
            "Preparing checkout"
        };
        if !claim_attempt(p, &key)? {
            continue;
        }
        let j = &mut p["reviews"][&key];
        j["phase"] = json!(label);
        j["worker"] = json!(std::process::id());
        timing::start(j, Stage::Github);
        claimed.push((key, j.clone()));
    }
    Ok(claimed)
}

pub(super) fn park(job: &V, pr: &V, ci: bool) -> App<()> {
    let pid = field(job, "project")?;
    let request = rebase::for_review(&load(pid)?, job, pr)?;
    db::edit(|data| {
        let p = db::current(data, pid)?;
        let k = field(job, "id")?;
        if p["reviews"][k] != *job
            || phase(job) != Some(Reviewing)
            || job["worker"] != std::process::id()
        {
            return Err("Review no longer active".into());
        }
        // Persist the grant and the outbound request together, or neither.
        let j = &mut p["reviews"][k];
        timing::finish(j);
        remove(j, "worker");
        machine::apply(j, Event::Conflict)?;
        j["observe_after"] = json!(now());
        extend(
            j,
            json!({"phase":"Review passed · Conflicts with main · Waiting for owner rebase",
            "waiting":request["id"],"advanced":pr["baseRefOid"],"paths":request["files"],
            "require_ci":ci,"next_check":now()+30.0}),
        );
        rebase::bind(p, &request)?;
        validate(p, &p["reviews"][k])
    })
}

pub(crate) fn waiting_for(p: &V, r: &V) -> bool {
    let Some(id) = r["review_id"].as_str() else {
        return false;
    };
    let j = &p["reviews"][id];
    phase(j) == Some(WaitingForOwner) && r["id"] == j["waiting"] && validate(p, j).is_ok()
}

pub(crate) fn owner_resolved(p: &mut V, r: &V, sha: &str) -> App<()> {
    if !waiting_for(p, r) {
        return Err("No active rebase wait".into());
    }
    let job = &mut p["reviews"][field(r, "review_id")?];
    machine::apply(job, Event::Attested)?;
    job["observe_after"] = json!(now());
    timing::start(job, Stage::CiWait);
    extend(
        job,
        json!({"next_check":0,
        "resolution":{"head":sha,"url":job["url"],"base":"main","base_oid":job["advanced"]},
        "phase":"Review passed · Waiting for rebased GitHub checks"}),
    );
    Ok(())
}

// Recheck the persisted link at recovery, verification and the locked
// transition to Merging. A normal rebase receipt never grants merge rights.
pub(super) fn validate(p: &V, j: &V) -> App<()> {
    verify_lead(p, j)?;
    let owner = rebase::bound_owner(p, j)?;
    let r = &p["rebases"][field(j, "waiting")?];
    if j["merge"] != true
        || j["approve"] != true
        || j["passed"] != true
        || j["review_outcome"] != "Approved"
        || j["base"] != "main"
        || j["project"] != p["id"]
        || j["sid"] != p["sid"]
        || !yes(&j["paths"])
        || j["paths"] != r["files"]
        || !j["require_ci"].is_boolean()
        || j["advanced"] == j["base_oid"]
        || !github::oid(string(&j["advanced"]))
        || r["id"] != j["waiting"]
        || r["review_id"] != j["id"]
        || r["project"] != j["project"]
        || !same_pr(r, j)
        || r["head"] != j["head"]
        || r["base"] != j["base"]
        || r["base_oid"] != j["advanced"]
        || r["owners"] != j["owners"]
        || !rebase::owns(r, owner)
        || r["recipient"] != owner["main_agent"]["thread"]
        || !rebase::requested(r)
    {
        return Err(failed(
            "Rebase invalidated",
            "Owner request changed. Request a fresh review.",
        ));
    }
    if phase(j) == Some(WaitingForOwner) {
        if r["resolved"].is_null() && j["resolution"].is_null() {
            return Ok(());
        }
    } else {
        let target = &j["resolution"];
        if r["feedback"][field(owner, "id")?]["state"] == "verified received"
            && github::oid(string(&r["resolved"]))
            && r["resolved"] != j["head"]
            && target["head"] == r["resolved"]
            && same_pr(target, j)
            && target["base"] == j["base"]
            && target["base_oid"] == j["advanced"]
        {
            return Ok(());
        }
    }
    Err(failed(
        "Resolution invalidated",
        "Check the owner receipt and pushed revision.",
    ))
}

pub(crate) fn due(p: &V, j: &V) -> bool {
    parked(j)
        && (validate(p, j).is_err()
            || (phase(j) != Some(ReadyToVerify)
                && j["next_check"].as_f64().unwrap_or_default() <= now()))
}

enum Transition {
    Retry,
    AwaitOwner {
        pushed: bool,
    },
    Checks {
        status: github::Checks,
        observed_ci: bool,
    },
    Stop(Error),
}

fn observe(j: &V, extra: &mut V, pr: Option<&V>) -> App<Transition> {
    Settings::verify(j)?;
    let owner = phase(j) == Some(WaitingForOwner);
    let Some(pr) = pr else {
        return Ok(Transition::Retry);
    };
    if pr["state"] != "OPEN" {
        return Err(failed(
            "PR no longer open",
            "PR closed or merged during rebase.",
        ));
    }
    // A verified resolution can enter a fresh round on the new base.
    // Never carry forward its approval or infer a push from an owner wait.
    if !owner
        && pr["baseRefOid"] != j["advanced"]
        && pr["baseRefName"] == j["base"]
        && pr["headRefOid"] == j["resolution"]["head"]
        && pr["isCrossRepository"] == false
        && pr["headRefName"] == j["resolve_once"]["branch"]
    {
        extra["revision_changed"] = json!(true);
        return Err(gate_error(
            Gate::BaseMoved,
            "PR base changed",
            "PR base changed during rebase. Review again.",
        ));
    }
    let changed = if pr["baseRefOid"] != j["advanced"] || pr["baseRefName"] != j["base"] {
        Some("PR base changed")
    } else if pr["isCrossRepository"] == true
        || (yes(&pr["headRefName"]) && pr["headRefName"] != j["resolve_once"]["branch"])
    {
        Some("PR target changed")
    } else if !owner && pr["headRefOid"] != j["resolution"]["head"] {
        Some("PR head changed")
    } else {
        None
    };
    if let Some(reason) = changed {
        extra["revision_changed"] = json!(true);
        return Err(failed(
            reason,
            format!("{reason} during rebase. Review again."),
        ));
    }
    if !yes(&pr["headRefName"]) || !pr["isCrossRepository"].is_boolean() {
        return Ok(Transition::Retry);
    }
    if owner {
        return Ok(Transition::AwaitOwner {
            pushed: pr["headRefOid"] != j["head"],
        });
    }
    Ok(Transition::Checks {
        observed_ci: github::head_has_ci(pr),
        status: github::checks(j, pr.clone(), extra)?,
    })
}

impl Transition {
    fn apply(self, p: &mut V, job: &V, mut extra: V) -> App<()> {
        let key = field(job, "id")?;
        // A receipt may have arrived while GitHub was responding.
        let next = if matches!(self, Self::AwaitOwner { pushed: true })
            && !rebase::delivered(&p["rebases"][field(job, "waiting")?])
        {
            extra["revision_changed"] = json!(true);
            Self::Stop(failed(
                "PR head changed",
                "Push before verified delivery. Review again.",
            ))
        } else {
            self
        };
        let j = &mut p["reviews"][key];
        let (delay, label) = match next {
            Self::Retry => (
                15.,
                "Review passed · GitHub evidence unavailable · Retrying",
            ),
            Self::AwaitOwner { .. } => (
                30.,
                "Review passed · Conflicts with main · Waiting for owner rebase",
            ),
            Self::Checks {
                status,
                observed_ci,
            } => {
                if observed_ci {
                    j["require_ci"] = json!(true);
                }
                match status {
                    github::Checks::Unavailable(_) => (
                        15.,
                        "Review passed · GitHub evidence unavailable · Retrying",
                    ),
                    github::Checks::Pending(_) => {
                        (5., "Review passed · Waiting for rebased GitHub checks")
                    }
                    github::Checks::Ready => {
                        machine::apply(j, Event::ChecksPassed)?;
                        timing::start(j, Stage::Queue);
                        j["phase"] = json!("Review passed · Rebased head ready for verification");
                        return Ok(());
                    }
                    github::Checks::Blocked(reason) => {
                        github::record_gate_failure(&mut extra, reason);
                        return finish(p, key, Event::Complete(ReviewOutcome::MergeBlocked), extra);
                    }
                }
            }
            Self::Stop(e) => {
                github::record_gate_failure(&mut extra, e);
                return finish(p, key, Event::Complete(ReviewOutcome::Failed), extra);
            }
        };
        machine::apply(j, Event::Pending)?;
        j["phase"] = json!(label);
        j["next_check"] = json!(now() + delay);
        Ok(())
    }
}

pub(crate) fn needs_observation(p: &V, j: &V) -> bool {
    due(p, j) || auto::due(j) || ci_due(j)
}
pub(super) fn find<'a>(prs: &'a [V], j: &V) -> Option<&'a V> {
    prs.iter().find(|pr| {
        same_pr(pr, j)
            && pr["githubObservedAt"].as_f64().is_some_and(|at| {
                at > j["observe_after"].as_f64().unwrap_or_default() && at <= now()
            })
    })
}

// Check the publication order again under the registry lock. A missing
// observation already follows the ordinary unavailable-evidence path.
pub(super) fn still_current(
    guard: &observations::Publication,
    job: &V,
    pr: Option<&V>,
) -> App<bool> {
    let Some(pr) = pr else { return Ok(true) };
    guard.current(
        field(job, "url")?,
        pr["githubObservedAt"].as_f64().unwrap_or_default(),
    )
}

// A single demand set across both kinds of waits. Cache evidence can wake
// a worker, but the worker still checks the exact revision and all live gates.
pub(crate) fn reconcile(p: &V) -> App<()> {
    let keys = jobs(p)
        .filter(|j| needs_observation(p, j))
        .map(|j| graphql::Key::pull(field(j, "url")?))
        .collect::<App<Vec<_>>>()?;
    // A failed lookup still advances backoff and enforces deadlines.
    let observations = pr_cache::observations(keys);
    let prs = observations.as_deref().unwrap_or_default();
    reconcile_submissions(p, prs)?;
    auto::tick(p, prs)?;
    observe_ci(p, prs)?;
    for job in jobs(p).filter(|j| due(p, j)) {
        let mut extra = json!({});
        let pr = find(prs, job);
        let result = validate(p, job).and_then(|_| observe(job, &mut extra, pr));
        db::edit_observed(|data, guard| {
            let current = db::current(data, field(p, "id")?)?;
            let key = field(job, "id")?;
            if current["reviews"][key] != *job {
                return Ok(());
            }
            // A hook or a newer refresh may have published while we waited
            // for the registry lock. Discard stale diagnostics as well.
            let result = if still_current(guard, job, pr)? {
                result
            } else {
                extra = json!({});
                Ok(Transition::Retry)
            };
            validate(current, job)
                .and(result)
                .unwrap_or_else(Transition::Stop)
                .apply(current, job, extra)
        })?;
    }
    observations.map(|_| ())
}

#[test]
fn parked_pr_keeps_url_and_releases_capacity() {
    for state in [WaitingForOwner, WaitingForChecks, ReadyToVerify] {
        let mut project = json!({"reviews":{"waiting":{"state":state,"url":"held"}}});
        for i in 0..MAX_ACTIVE_REVIEWS - 1 {
            project["reviews"][i.to_string()] = json!({"state":Reviewing});
        }
        assert!(check_capacity(&project, "held", false).is_err());
        assert!(check_capacity(&project, "held", true).is_err());
        assert!(check_capacity(&project, "free", false).is_ok());
        assert_eq!(dispatchable(&project), state == ReadyToVerify);
        project["reviews"]["last"] = json!({"state":Verifying});
        assert!(!dispatchable(&project));
        assert!(check_capacity(&project, "free", false).is_err());
    }
}

#[test]
fn terminal_rebase_outcomes_release_the_pr() {
    for outcome in [
        ReviewOutcome::Failed,
        ReviewOutcome::Cancelled,
        ReviewOutcome::MergeBlocked,
    ] {
        let project = json!({"reviews":{"attempt":{"state":outcome,"merge":true,
            "review_outcome":"Approved","url":"held","waiting":"rb-attempt"}}});
        assert!(check_capacity(&project, "held", false).is_ok());
        assert!(check_capacity(&project, "held", true).is_ok());
    }
}

#[test]
fn auto_reservation_transfers_to_queue_before_parked_verification() {
    let mut p = json!({"reviews":{}});
    let expires = now() + 3600.;
    let worker = std::process::id();
    for i in 0..MAX_ACTIVE_REVIEWS - 1 {
        let id = i.to_string();
        p["reviews"][&id] =
            json!({"project":"p","id":id,"worker":worker,"expires":expires,"state":Reviewing});
    }
    p["reviews"]["resolve"] =
        json!({"project":"p","id":"resolve","state":ReadyToVerify,"expires":expires});
    p["reviews"]["auto"] = json!({"state":"Preflight blocked","head":"a".repeat(40),"auto":{"step":{"Check":"b".repeat(40)},
        "round":1,"limit":6,"seen":["a".repeat(40)],"until":expires,"poll":0,"attempts":0}});
    assert!(auto::waiting(&p["reviews"]["auto"]));
    assert!(check_capacity(&p, "free", false).is_err());
    assert!(!dispatchable(&p));
    assert!(claim(&mut p, "p").unwrap().is_empty());
    p["reviews"]["auto"]["auto"]["step"] = json!({"Next":"retry"});
    p["reviews"]["retry"] = json!({"project":"p","id":"retry","state":Queued,"expires":expires});
    assert!(dispatchable(&p));
    let started = claim(&mut p, "p").unwrap();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].0, "retry");
    // Legacy overbooking must never start an eleventh worker.
    p["reviews"]["extra"] =
        json!({"project":"p","id":"extra","state":Configured,"expires":expires});
    assert!(!dispatchable(&p));
    assert!(claim(&mut p, "p").unwrap().is_empty());
    p["reviews"]["retry"]["state"] = json!("Passed");
    assert_eq!(claim(&mut p, "p").unwrap()[0].0, "extra");
    p["reviews"]["extra"]["state"] = json!("Cancelled");
    assert_eq!(dispatch_plan(&p).next().unwrap()["id"], "resolve");
    // Capacity alone cannot authorize a parked job without a resolution.
    let parked = &p["reviews"]["resolve"];
    assert!(validate(&p, parked).is_err());
    assert!(machine::decide(parked, Event::Claim).is_err());
}

// M is terminal. Observing pending CI can only create feedback. It never
// creates an attempt, reuses approval or reserves a merge.
pub(crate) fn watching_ci(j: &V) -> bool {
    j["ci_poll"].is_number()
        && j["expires"].as_f64().is_some_and(|t| now() < t)
        && matches!(machine::Mode::read(j), Ok(machine::Mode::Once))
        && Gate::read(j) == Gate::Pending
        && matches!(
            outcome(j),
            Some(ReviewOutcome::PreflightBlocked | ReviewOutcome::MergeBlocked)
        )
}
fn ci_due(j: &V) -> bool {
    watching_ci(j) && j["ci_poll"].as_f64().is_some_and(|t| t <= now())
}
fn observe_ci(p: &V, prs: &[V]) -> App<()> {
    for j in jobs(p).filter(|j| ci_due(j)) {
        let key = field(j, "id")?;
        let url = field(j, "url")?;
        let target = merge_target(j);
        // Actions is a network read. Revalidate the job and observation
        // under the lock before committing the result.
        let observed = find(prs, j);
        let failed = observed.is_some_and(|pr| ci::confirmed_failure(j, pr));
        db::edit_observed(|data, guard| {
            let current = db::current(data, field(p, "id")?)?;
            if current["reviews"][key] != *j || !ci_due(j) {
                return Ok(());
            }
            remove(&mut current["reviews"][key], "ci_poll");
            if latest(current, url).is_none_or(|last| last["id"] != key)
                || verify_assignment(current, j).is_err()
            {
                return Ok(());
            }
            let live = &mut current["reviews"][key];
            if !still_current(guard, j, observed)? {
                live["ci_poll"] = json!(now() + 15.);
                return Ok(());
            }
            if let Some(pr) = observed {
                if pr["state"] != "OPEN"
                    || github::revision(pr)
                        != (&target["head"], &target["base"], &target["base_oid"])
                {
                    return Ok(());
                }
                match github::ci(pr) {
                    Some("FAILURE") if failed => {
                        live["gate"] = json!(Gate::CiFailed);
                        live["failure_reason"] = json!("CI failed");
                        live["error"] = json!("Checks failed after pending. M ended.");
                        feedback::enqueue(current, key);
                        return Ok(());
                    }
                    Some("SUCCESS") => return Ok(()),
                    _ => (),
                }
            }
            live["ci_poll"] = json!(now() + 60.);
            Ok(())
        })?;
    }
    Ok(())
}
