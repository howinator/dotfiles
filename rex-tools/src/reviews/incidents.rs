//! A delivery attempt belongs to one report. Its findings outlive the attempt.
use super::*;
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
    needs_fix(job)
        || yes(&job["blocking"])
        || (job["failed_command"] == true
            && !yes(&job["verification_blocker"])
            && !job["auto"].is_null())
}

pub(super) fn open(job: &V) -> impl Iterator<Item = (&str, &V)> {
    list(&job["owners"]).iter().filter_map(move |id| {
        let id = id.as_str()?;
        let entry = &job["feedback"][id];
        (entry.is_object() && actionable(job) && decision(entry).is_none()).then_some((id, entry))
    })
}

pub(super) fn missed(job: &V) -> bool {
    open(job).any(|(_, e)| e["state"] != "verified received")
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
    let (id, entry) = open(job).min_by_key(|(_, e)| e["state"] == "verified received")?;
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
        "verified received" => ("delivered", "ack-review"),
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
    for old in jobs(p)
        .rev()
        .filter(|j| same_pr(j, next) && j["head"] == next["head"])
    {
        if let Some((owner, _)) = open(old).next() {
            let key = field(old, "id")?;
            let finding = terminal::clip(&notice_detail(old), 80);
            return Err(format!(
                "Unchanged head · rex-project reviews {key} · {finding} · {owner} ack-review {key} or lead dismiss-review {key}"
            ).into());
        }
    }
    Ok(())
}

pub(super) fn acknowledge(job: &mut V, owner: &str) {
    if job["feedback"][owner].is_object() && decision(&job["feedback"][owner]).is_none() {
        job["feedback"][owner]["decision"] = json!(Decision::Acknowledged);
    }
}

pub fn resolve(p: &V, here: &V, key: &str, choice: Decision) -> App<()> {
    let job = &p["reviews"][key];
    let pid = field(p, "id")?;
    if job["id"] != key || job["project"] != pid || open(job).next().is_none() {
        return Err("No outstanding findings for this review".into());
    }
    let (actor, label) = match choice {
        Decision::Acknowledged => (auto::sender(p, here, job)?, "acknowledged"),
        Decision::Dismissed => {
            let lead = db::leader(p);
            let panes = routing::snapshot(field(p, "sid")?)?;
            let pane = routing::main_pane(lead, list(&panes)).ok_or("Unverified lead")?;
            if !yes(&lead["main_agent"]["thread"])
                || pane["id"] != here["block_id"]
                || lead["window"] != here["window_id"]
                || yes(&pane["side_chat"])
            {
                return Err("Dismiss from the project lead's main pane".into());
            }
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
        for (owner, _) in open(job) {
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
    next["head"] = json!("09c1bc94");
    check(&p, &next).unwrap();
    next["head"] = json!("390a1b5c");
    acknowledge(&mut p["reviews"]["first"], "a");
    assert!(check(&p, &next).is_err());
    p["reviews"]["first"]["feedback"]["b"]["decision"] = json!("dismissed");
    check(&p, &next).unwrap();
    assert!(prior_approval(&p, &next).is_none());
}
