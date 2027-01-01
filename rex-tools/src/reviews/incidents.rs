//! A delivery attempt belongs to one report. Its findings outlive the attempt.
use super::*;
use graphql::LookupOrder;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Acknowledged,
    Dismissed,
}

pub(super) fn decision(entry: &V) -> Option<Decision> {
    serde_json::from_value(entry["decision"].clone()).ok()
}

pub(super) fn actionable(job: &V) -> bool {
    // The verdict outlives the automatic series and its permission to send.
    outcome(job).is_some_and(|o| o.feedback() == Feedback::Fix)
        || yes(&job["blocking"])
        || (job["failed_command"] == true
            && !yes(&job["verification_blocker"])
            && !job["auto"].is_null())
}

fn undecided(job: &V) -> impl Iterator<Item = (&str, &V)> {
    list(&job["owners"]).iter().filter_map(move |id| {
        let id = id.as_str()?;
        let entry = &job["feedback"][id];
        (entry.is_object() && decision(entry).is_none()).then_some((id, entry))
    })
}

// A live CI fix request also needs owner input, but a successful check
// rerun can clear it on the same head without resolving code findings.
pub(super) fn requests(job: &V) -> impl Iterator<Item = (&str, &V)> {
    undecided(job).filter(|_| !closed(job) && (actionable(job) || auto::fixing(job)))
}

fn unresolved(job: &V) -> impl Iterator<Item = (&str, &V)> {
    undecided(job).filter(|_| actionable(job))
}

pub(super) fn open(job: &V) -> impl Iterator<Item = (&str, &V)> {
    unresolved(job).filter(|_| !closed(job))
}

pub(super) fn closed(job: &V) -> bool {
    job["feedback_closed"].is_string() || job["auto"]["step"] == "MergedExternally"
}

// PR lifecycle is independent of verdict, receipt and owner decision. A close
// retires pending input across the PR. Reopening restores the findings only.
#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "UPPERCASE")]
pub(super) enum Lifecycle {
    Open,
    Closed,
    Merged,
}

// Even an OPEN lookup with no visible change orders later responses.
// Keep it outside the worker's exact job snapshot, including after publication.
#[derive(Clone, Copy, Deserialize, Serialize)]
struct Observation {
    order: LookupOrder,
    state: Lifecycle,
}

fn feedback_changes(job: &V, state: Lifecycle) -> bool {
    unresolved(job).next().is_some()
        && match state {
            Lifecycle::Open => job["feedback_closed"] == "CLOSED",
            Lifecycle::Closed => !closed(job),
            Lifecycle::Merged => job["feedback_closed"] != "MERGED",
        }
}

pub(super) fn observe(p: &mut V, url: &str, state: Lifecycle) {
    apply(p, url, state, None, |_, _| true);
}

// The lookup belongs to the reports present when it started. Compare their
// identities, then use live owner decisions, receipts and grant state under
// lock. Ordering is by lookup start, independent of the registry snapshot.
pub(super) fn observe_snapshot(
    current: &mut V,
    prior: &V,
    url: &str,
    order: LookupOrder,
    state: Lifecycle,
) {
    if current["sid"] != prior["sid"] {
        return;
    }
    apply(current, url, state, Some(order), |key, job| {
        let old = &prior["reviews"][key];
        old == job
            || (old["id"] == key
                && job["id"] == key
                && same_pr(old, job)
                && old["head"] == job["head"])
    });
}

// The worker owns an exact snapshot of its job until publication. Store
// observations alongside it so a refresh cannot invalidate that snapshot.
// OPEN here means reopened: findings are live again, but the grant expired.
const PENDING: &str = "pending_review_lifecycle";

pub(super) fn grant_retired(p: &V, key: &str) -> bool {
    !p[PENDING][key].is_null()
}

pub(super) fn published(p: &mut V, key: &str) -> App<()> {
    if !grant_retired(p, key) {
        return Ok(());
    }
    let state = Lifecycle::deserialize(&p[PENDING][key])?;
    remove(&mut p[PENDING], key);
    if p[PENDING].as_object().is_some_and(|m| m.is_empty()) {
        remove(p, PENDING);
    }
    let changed = match state {
        Lifecycle::Open => auto::observe_lifecycle(p, key, Lifecycle::Closed),
        Lifecycle::Closed | Lifecycle::Merged => reconcile(p, key, state),
    };
    if changed {
        feedback::close_alerts(p);
    }
    Ok(())
}

fn apply(
    p: &mut V,
    url: &str,
    state: Lifecycle,
    order: Option<LookupOrder>,
    accepts: impl Fn(&str, &V) -> bool,
) {
    let keys: Vec<_> = p["reviews"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, job)| string(&job["url"]).eq_ignore_ascii_case(url) && accepts(key, job))
        .map(|(key, _)| key.clone())
        .collect();
    let mut changed = false;
    for key in keys {
        let mut reopened = false;
        if let Some(order) = order {
            let latest = &mut p["review_observations"][&key];
            let prior = Observation::deserialize(&*latest).ok();
            // Aliases in one response are simultaneous. As in PR display,
            // a complete close wins a tie. Only a later lookup can reopen.
            if prior.is_some_and(|v| {
                v.state == Lifecycle::Merged
                    || (v.order == order
                        && v.state == Lifecycle::Closed
                        && state == Lifecycle::Open)
            }) {
                continue;
            }
            if let Some(newer) = prior.filter(|v| v.order > order && state != Lifecycle::Merged) {
                // A late close still retires the old grant and unsent input.
                // Apply the later reopen before exposing findings or alerts.
                if state != Lifecycle::Closed || newer.state != Lifecycle::Open {
                    continue;
                }
                reopened = true;
            } else {
                *latest = json!(Observation { order, state });
            }
        }
        if active(&p["reviews"][&key]) {
            if p[PENDING][&key] != "MERGED" && (state != Lifecycle::Open || grant_retired(p, &key))
            {
                p[PENDING][&key] = json!(if reopened { Lifecycle::Open } else { state });
            }
        } else {
            changed |= reconcile(p, &key, state);
            if reopened {
                changed |= reconcile(p, &key, Lifecycle::Open);
            }
        }
    }
    if changed {
        feedback::close_alerts(p);
    }
}

fn reconcile(p: &mut V, key: &str, state: Lifecycle) -> bool {
    let changed = auto::observe_lifecycle(p, key, state);
    let job = &mut p["reviews"][key];
    if !feedback_changes(job, state) {
        return changed;
    }
    match state {
        Lifecycle::Open => remove(job, "feedback_closed"),
        Lifecycle::Closed | Lifecycle::Merged => {
            job["feedback_closed"] = json!(state);
            for owner in list(&job["owners"]).to_vec() {
                let id = string(&owner);
                if !auto::externally_merged(job) && job["feedback"][id]["state"] == "pending" {
                    job["feedback"][id]["state"] = json!("superseded");
                }
            }
        }
    }
    true
}

// Unlike a display row, a lifecycle observation is an event. The newest
// state determines visibility, but every closure retires the old grant.
#[derive(Clone)]
pub(crate) struct Observed {
    pub url: String,
    order: LookupOrder,
    state: Lifecycle,
}

impl Observed {
    pub fn read(order: LookupOrder, pr: &V) -> Option<Self> {
        if yes(&pr["incomplete"]) || yes(&pr["stale"]) || yes(&pr["localAt"]) {
            return None;
        }
        Some(Self {
            url: pr["url"].as_str()?.to_ascii_lowercase(),
            order,
            state: Lifecycle::deserialize(&pr["state"]).ok()?,
        })
    }
}

pub(crate) fn refresh(p: &V, prs: impl IntoIterator<Item = Observed>) -> App<()> {
    let mut observations: Vec<_> = prs
        .into_iter()
        .filter(|pr| jobs(p).any(|j| string(&j["url"]).eq_ignore_ascii_case(&pr.url)))
        .collect();
    observations.sort_by_key(|pr| pr.order);
    if observations.is_empty() {
        return Ok(());
    }
    db::edit(|data| {
        let current = db::current(data, field(p, "id")?)?;
        for Observed { url, order, state } in observations {
            observe_snapshot(current, p, &url, order, state);
        }
        Ok(())
    })
}

pub(super) fn suspended(job: &V) -> bool {
    job["feedback_closed"] == "CLOSED"
        && unresolved(job).any(|(_, entry)| !feedback::delivered_verdict(entry))
}

pub(super) fn missed(job: &V) -> bool {
    open(job).any(|(_, e)| !feedback::delivered_verdict(e))
}

pub(super) fn same_pr(a: &V, b: &V) -> bool {
    string(&a["url"]).eq_ignore_ascii_case(string(&b["url"]))
}

// The latest report and the original alert can each point at a different
// review. Include unresolved siblings without changing which report owns chat.
pub fn related<'a>(p: &'a V, job: &'a V) -> impl Iterator<Item = String> + 'a {
    jobs(p)
        .rev()
        .filter(move |j| j["id"] != job["id"] && same_pr(j, job) && missed(j))
        .map(|j| {
            format!(
                "Outstanding feedback · rex-project reviews {} · {} · {}",
                string(&j["id"]),
                history::revision(j),
                terminal::clip(&notice_detail(j), 120)
            )
        })
}

pub fn banner(p: &V, url: Option<&str>, width: usize) -> Option<String> {
    let mut reports = jobs(p)
        .rev()
        .filter(|j| url.is_none_or(|u| string(&j["url"]).eq_ignore_ascii_case(u)));
    let current = url.and_then(|u| latest(p, u));
    let job = reports.find(|j| missed(j)).or(current)?;
    let (id, entry) = open(job).min_by_key(|(_, e)| feedback::delivered_verdict(e))?;
    let number = string(&job["url"]).rsplit('/').next()?;
    let name = entry["name"].as_str().unwrap_or(id);
    let age = entry["since"]
        .as_f64()
        .map(|t| format!("{}m", ((now() - t) / 60.) as u64))
        .unwrap_or_else(|| "age ?".into());
    let state = string(&entry["state"]);
    let key = string(&job["id"]);
    let priority = current
        .filter(|j| active(j) || matches!(outcome(j), Some(ReviewOutcome::VerifyMerge)))
        .map(|j| format!("{} · ", outcome_line(j)))
        .unwrap_or_default();
    let width = width.saturating_sub(composer::cells(&priority));
    if entry["state"] == "pending" {
        if let Some(line) = feedback::blocked(
            id,
            entry,
            width.saturating_sub(number.len() + key.len() + 16),
        ) {
            return Some(format!("{priority}#{number} blocked · {line} · {key}"));
        }
    }
    let (reason, action) = match state {
        "pending" => ("pending", "Check prompt"),
        "superseded" => (state, "Read"),
        "verified received" if feedback::delivered_verdict(entry) => ("delivered", "ack-review"),
        "verified received" => ("planning receipt only", "Read"),
        "checking" => (state, "Wait"),
        _ => (state, "Check thread, don't resend"),
    };
    let prefix = format!("#{number} blocked · ");
    let tail = format!(
        " · {age} · {} · {action} {}",
        terminal::clip(reason, 22),
        string(&job["id"])
    );
    Some(format!(
        "{priority}{prefix}{}{tail}",
        terminal::clip(
            name,
            width
                .saturating_sub(composer::cells(&prefix) + composer::cells(&tail))
                .max(6)
        )
    ))
}

// A changed base alone does not establish that the owner edited the code.
pub(super) fn check(p: &V, next: &V) -> App<()> {
    // GitHub-only merge explicitly skips local review. Its own approval,
    // CI, confirmation and live revision checks still apply.
    if remote(next) {
        return Ok(());
    }
    for old in jobs(p)
        .rev()
        .filter(|j| same_pr(j, next) && j["head"] == next["head"])
    {
        if let Some((owner, _)) = unresolved(old).next() {
            let key = field(old, "id")?;
            let finding = terminal::clip(&notice_detail(old), 80);
            return Err(format!(
                "Unchanged head · rex-project reviews {key} · {finding} · {owner} ack-review {key} or lead dismiss-review {key}"
            ).into());
        }
    }
    Ok(())
}

pub(super) fn acknowledge(p: &mut V, key: &str, owner: &str) {
    let job = &mut p["reviews"][key];
    if job["feedback"][owner].is_object() && decision(&job["feedback"][owner]).is_none() {
        job["feedback"][owner]["decision"] = json!(Decision::Acknowledged);
        feedback::close_alerts(p);
    }
}

pub fn resolve(p: &V, here: &V, key: &str, choice: Decision) -> App<()> {
    let job = &p["reviews"][key];
    let pid = field(p, "id")?;
    if job["id"] != key || job["project"] != pid || requests(job).next().is_none() {
        return Err("No outstanding findings for this review".into());
    }
    let (actor, label) = match choice {
        Decision::Acknowledged => (auto::sender(p, here, job)?, "acknowledged"),
        Decision::Dismissed => {
            let lead = db::leader(p);
            auto::verify_command(p, here, lead)
                .map_err(|_| "Dismiss from the project lead's main pane")?;
            (lead, "dismissed")
        }
    };
    let TaskId(id) = TaskId::read(actor)?;
    db::edit(|data| {
        let current = db::current(data, pid)?;
        if current["sid"] != p["sid"]
            || current["reviews"][key] != *job
            || db::task(current, id)? != actor
            || db::leader(current) != db::leader(p)
        {
            return Err("Review or assignment changed".into());
        }
        let mut changed = false;
        for (owner, _) in requests(job) {
            match choice {
                Decision::Acknowledged if owner != id => continue,
                Decision::Acknowledged | Decision::Dismissed => {
                    current["reviews"][key]["feedback"][owner]["decision"] = json!(choice);
                    changed = true;
                }
            }
        }
        if !changed {
            return Err("Already resolved".into());
        }
        if matches!(choice, Decision::Dismissed) && auto::fixing(job) {
            auto::cancel(&mut current["reviews"][key])?;
        }
        feedback::close_alerts(current);
        db::record(current, &format!("Review {key} {label} by {id}"))
    })?;
    println!("Review {key} {label}. No merge authorized.");
    Ok(())
}

#[test]
fn overlapping_lookups_span_publication_and_owner_decisions() {
    use Lifecycle::{Closed, Merged, Open};
    let url = "https://github.com/example/repo/pull/96";
    let initial = json!({"sid":"s","reviews":{"first":{
        "id":"first","head":"a".repeat(40),"url":url,"state":"Reviewing","owners":["two"],
        "auto":{"step":"Running","round":1,"limit":6,"seen":["a".repeat(40)],"poll":0,"until":1,"attempts":0}
    },"sibling":{
        "id":"sibling","head":"b","url":url,"state":"Changes requested","owners":["one"],
        "feedback":{"one":{"state":"verified received"}}
    }}});
    for (older, newer, expected) in [
        (Closed, Open, None),
        (Open, Closed, Some("CLOSED")),
        (Merged, Open, Some("MERGED")),
        (Open, Merged, Some("MERGED")),
    ] {
        for delayed in [false, true] {
            for publish_at in 0..=2 {
                let mut p = initial.clone();
                let mut responses = [(LookupOrder(1), older), (LookupOrder(2), newer)];
                if delayed {
                    responses.reverse();
                }
                for index in 0..=2 {
                    if index == publish_at {
                        let job = &mut p["reviews"]["first"];
                        job["state"] = json!("Changes requested");
                        job["auto"]["step"] = json!("Fix");
                        job["feedback"] =
                            json!({"two":{"state":"unknown","delivery_id":"original"}});
                        published(&mut p, "first").unwrap();
                        acknowledge(&mut p, "sibling", "one");
                    }
                    if let Some(&(order, state)) = responses.get(index) {
                        observe_snapshot(&mut p, &initial, url, order, state);
                    }
                }
                let job = &p["reviews"]["first"];
                assert_eq!(job["feedback_closed"].as_str(), expected);
                assert_eq!(missed(job), expected.is_none());
                assert!(!auto::waiting(job));
                assert_eq!(
                    p["reviews"]["sibling"]["feedback"]["one"]["decision"],
                    "acknowledged"
                );
                assert_eq!(
                    job["feedback"]["two"],
                    json!({"state":"unknown","delivery_id":"original"})
                );
            }
        }
    }
}

#[test]
fn stale_or_mismatched_open_cannot_hide_a_newer_closure() {
    let url = "https://github.com/example/repo/pull/96";
    let mut current = json!({"sid":"s","reviews":{"first":{
        "id":"first","head":"a".repeat(40),"url":url,"state":"Changes requested",
        "feedback_closed":"CLOSED","owners":["one","two"],"feedback":{
            "one":{"state":"unknown","delivery_id":"original"},
            "two":{"state":"superseded"}
        }
    }}});
    let initial = current.clone();
    observe_snapshot(
        &mut current,
        &initial,
        url,
        LookupOrder(2),
        Lifecycle::Closed,
    );
    let prior = current.clone();
    current["reviews"]["first"]["feedback"]["one"]["state"] = json!("verified received");
    let saved = current.clone();
    let mut before_close = prior.clone();
    remove(&mut before_close["reviews"]["first"], "feedback_closed");
    let mut different_revision = prior.clone();
    different_revision["reviews"]["first"]["head"] = json!("b");
    for (order, stale) in [(1, before_close), (3, different_revision)] {
        observe_snapshot(
            &mut current,
            &stale,
            url,
            LookupOrder(order),
            Lifecycle::Open,
        );
        assert_eq!(current, saved);
    }
    observe_snapshot(&mut current, &prior, url, LookupOrder(4), Lifecycle::Open);
    let job = &current["reviews"]["first"];
    assert!(!closed(job));
    assert_eq!(job["feedback"], saved["reviews"]["first"]["feedback"]);
    assert!(missed(job));
}

#[test]
fn receipts_do_not_release_unchanged_heads() {
    let mut p = json!({"reviews":{"first":{
        "url":"https://github.com/example/repo/pull/96","head":"390a1b5c","id":"first",
        "state":"Changes requested","blocking":"Repeated finding","owners":["a","b"],
        "feedback":{"a":{"state":"superseded"},"b":{"state":"verified received"}}
    }}});
    let mut next = json!({"url":"https://github.com/Example/Repo/pull/96","head":"390a1b5c","base_oid":"other"});
    for status in [
        "pending",
        "superseded",
        "unknown",
        "draft_possible",
        "receipt unavailable",
        "verified received",
    ] {
        p["reviews"]["first"]["feedback"]["a"]["state"] = json!(status);
        for merge in [true, false] {
            next["merge"] = json!(merge);
            assert!(check(&p, &next)
                .unwrap_err()
                .to_string()
                .contains("Repeated finding"));
        }
    }
    assert!(!missed(&p["reviews"]["first"]));
    p["reviews"]["first"]["feedback"]["a"]["purpose"] = json!("planning");
    assert!(missed(&p["reviews"]["first"]));
    assert!(check(&p, &next).is_err());
    next["head"] = json!("09c1bc94");
    check(&p, &next).unwrap();
    next["head"] = json!("390a1b5c");
    acknowledge(&mut p, "first", "a");
    assert!(check(&p, &next).is_err());
    p["reviews"]["first"]["feedback"]["b"]["decision"] = json!("dismissed");
    check(&p, &next).unwrap();
    assert!(prior_approval(&p, &next).is_none());
}
