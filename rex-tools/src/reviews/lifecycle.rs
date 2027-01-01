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
        let j = &mut p["reviews"][&key];
        if j["project"] != pid || j["id"] != key {
            return Err("Invalid queued review".into());
        }
        let (state, label) = if phase(j) == Some(ReadyToVerify) {
            (Verifying, "Checking resolved revision")
        } else {
            (Reviewing, "Preparing checkout")
        };
        extend(
            j,
            json!({"state":state,"phase":label,"worker":std::process::id()}),
        );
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
        extend(
            j,
            json!({"state":WaitingForOwner,"phase":"Review passed · Conflicts with main · Waiting for owner rebase",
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
    timing::start(job, Stage::CiWait);
    extend(
        job,
        json!({"state":WaitingForChecks,"next_check":0,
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
        if rebase::delivered(r)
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

fn observe(j: &V, extra: &mut V) -> App<Transition> {
    Settings::verify(j)?;
    let url = field(j, "url")?;
    let owner = phase(j) == Some(WaitingForOwner);
    let response = if owner {
        github::branch(url)
    } else {
        github::observe_url(url)
    };
    let Ok(pr) = response else {
        return Ok(Transition::Retry);
    };
    if pr["state"] != "OPEN" {
        return Err(failed(
            "PR no longer open",
            "PR closed or merged during rebase.",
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
        observed_ci: github::head_has_ci(&pr),
        status: github::checks(j, pr, extra)?,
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
        let retry = || json!({"phase":"Review passed · GitHub evidence unavailable · Retrying","next_check":now()+15.0});
        let fields = match next {
            Self::Retry => retry(),
            Self::AwaitOwner { .. } => {
                json!({"next_check":now()+30.0,"phase":"Review passed · Conflicts with main · Waiting for owner rebase"})
            }
            Self::Checks {
                status,
                observed_ci,
            } => {
                if observed_ci {
                    p["reviews"][key]["require_ci"] = json!(true);
                }
                match status {
                    github::Checks::Unavailable(_) => retry(),
                    github::Checks::Pending(_) => {
                        json!({"next_check":now()+5.0,"phase":"Review passed · Waiting for rebased GitHub checks"})
                    }
                    github::Checks::Ready => {
                        timing::start(&mut p["reviews"][key], Stage::Queue);
                        json!({"state":ReadyToVerify,"phase":"Review passed · Rebased head ready for verification"})
                    }
                    github::Checks::Blocked(reason) => {
                        github::record_gate_failure(&mut extra, reason);
                        finish(p, key, ReviewOutcome::MergeBlocked, extra)?;
                        feedback::enqueue(p, key);
                        return Ok(());
                    }
                }
            }
            Self::Stop(e) => {
                github::record_gate_failure(&mut extra, e);
                return finish(p, key, ReviewOutcome::Failed, extra);
            }
        };
        extend(&mut p["reviews"][key], fields);
        Ok(())
    }
}

// One observation per due PR. Network calls never hold the registry lock.
// Discard stale observations, including cancellation during the query.
pub(crate) fn reconcile(p: &V) -> App<()> {
    for job in jobs(p).filter(|j| due(p, j)) {
        let mut extra = json!({});
        let result = validate(p, job).and_then(|_| observe(job, &mut extra));
        db::edit(|data| {
            let current = db::current(data, field(p, "id")?)?;
            let key = field(job, "id")?;
            if current["reviews"][key] != *job {
                return Ok(());
            }
            validate(current, job)
                .and(result)
                .unwrap_or_else(Transition::Stop)
                .apply(current, job, extra)
        })?;
    }
    Ok(())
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
    p["reviews"]["auto"] = json!({"state":"Preflight blocked","auto":{"step":{"Check":"fix"},
        "round":1,"limit":6,"seen":["initial"],"until":expires,"poll":0,"attempts":0}});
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
    assert_eq!(claim(&mut p, "p").unwrap()[0].0, "resolve");
    assert!(phase(&p["reviews"]["resolve"]) == Some(Verifying));
}
