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

pub(crate) fn dispatchable(p: &V) -> bool {
    jobs(p).any(queued)
        || (jobs(p).any(|j| phase(j) == Some(ReadyToVerify))
            && jobs(p).filter(|j| occupies_slot(j)).count() < MAX_ACTIVE_REVIEWS)
}

// Called under the same lock that reserves the worker. Parked PRs retain
// their URL reservation without occupying a review slot.
pub(crate) fn claim(p: &mut V, pid: &str) -> App<Vec<(String, V)>> {
    recover(p)?;
    let mut free = MAX_ACTIVE_REVIEWS.saturating_sub(jobs(p).filter(|j| occupies_slot(j)).count());
    let mut claimed = vec![];
    let keys = jobs(p)
        .filter(|j| queued(j) || phase(j) == Some(ReadyToVerify))
        .map(|j| string(&j["id"]).to_owned())
        .collect::<Vec<_>>();
    for key in keys {
        let j = &mut p["reviews"][&key];
        if j["project"] != pid || j["id"] != key {
            return Err("Invalid queued review".into());
        }
        let (state, label) = if phase(j) == Some(ReadyToVerify) {
            if free == 0 {
                continue;
            }
            free -= 1;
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
        || r["url"] != j["url"]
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
            && target["url"] == j["url"]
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
    Update(V),
    MergeBlocked,
}
fn observe(j: &V, extra: &mut V) -> App<Transition> {
    if phase(j) == Some(WaitingForOwner) {
        let pr = github::target(field(j, "url")?)?;
        if pr["baseRefOid"] != j["advanced"]
            || pr["baseRefName"] != j["base"]
            || pr["headRefName"] != j["resolve_once"]["branch"]
            || pr["isCrossRepository"] != false
        {
            return Err(failed(
                "PR target changed",
                "PR target changed during rebase. Review again.",
            ));
        }
        return Ok(Transition::Update(json!({"next_check":now()+30.0})));
    }
    Ok(match github::checks(j, extra)? {
        github::Checks::Pending => Transition::Update(json!({"next_check":now()+5.0})),
        github::Checks::Ready => Transition::Update(
            json!({"state":ReadyToVerify,"phase":"Review passed · Rebased head ready for verification"}),
        ),
        github::Checks::Blocked => Transition::MergeBlocked,
    })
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
            match validate(current, job).and(result) {
                Ok(Transition::Update(fields)) => extend(&mut current["reviews"][key], fields),
                Ok(Transition::MergeBlocked) => {
                    finish(current, key, ReviewOutcome::MergeBlocked, extra)?;
                    feedback::enqueue(current, key);
                }
                Err(e) => {
                    github::record_gate_failure(&mut extra, e);
                    finish(current, key, ReviewOutcome::Failed, extra)?;
                }
            }
            Ok(())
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
