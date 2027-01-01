//! One notification per review and owner, and one per project and merge SHA.
//! Only a pending entry can initiate input. Recovery checks the receipt.
use super::*;
use delivery::DeliveryOutcome;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs::File;
use std::time::{Duration, Instant};

// Reserved for confirmed merges and auto-merge intervention notices.
const LEAD: &str = "@lead";
fn collection(key: &str) -> &'static str {
    if key.starts_with("rb-") {
        "rebases"
    } else {
        "reviews"
    }
}
pub fn all(p: &V) -> impl Iterator<Item = &V> {
    jobs(p).chain(rebase::requests(p).filter(|j| {
        rebase::deliverable(j) || j["feedback"][string(&j["owners"][0])]["state"] != "pending"
    }))
}
// Independent of merge and stop receipts, including uncertain attempts.
const ALERT: &str = "@blocked";
fn to_lead(recipient: &str) -> bool {
    matches!(recipient, LEAD | ALERT)
}

fn confirmed_merge(job: &V) -> bool {
    job["state"] == "Merged" && job["merge"] == true && github::oid(string(&job["commit"]))
}

pub fn lead_notice(job: &V) -> bool {
    (confirmed_merge(job)
        || job["escalated"] == true
        || !job["invalid_auto"].is_null()
        || job["auto"]["step"]["Stopped"].is_string())
        && job["feedback"][LEAD].is_object()
}
pub(super) fn intervene(job: &mut V) {
    job["feedback"][LEAD] = json!({"state":"pending","reason":"awaiting delivery","since":now()});
}

// Once a request may have reached the owner, another attempt on the
// same revision cannot safely send it again, even after a daemon restart.
fn sent(old: &V, j: &V, owner: &str) -> bool {
    let entry = &old["feedback"][owner];
    old["id"] != j["id"]
        && same_pr(old, j)
        && merge_target(old)["head"] == merge_target(j)["head"]
        && merge_target(old)["base_oid"] == merge_target(j)["base_oid"]
        && (yes(&entry["delivery_id"])
            || yes(entry)
                && !matches!(
                    string(&entry["state"]),
                    "pending" | "superseded" | "duplicate"
                ))
}

// The same gate can produce an evidence-only M notice, an Auto fix
// or a planning pointer. Preserve possible legacy Auto sends after the
// series has moved on and the original step no longer says Fix.
fn sent_fix(old: &V, job: &V, owner: &str) -> bool {
    if !sent(old, job, owner) {
        return false;
    }
    match serde_json::from_value(old["feedback"][owner]["purpose"].clone()) {
        Ok(Purpose::AutoFix) => true,
        Ok(Purpose::Planning) => false,
        Ok(Purpose::Notice) => ci_fix(old),
        Err(_) => !old["auto"].is_null() || ci_fix(old),
    }
}

pub(crate) fn prior_rebase_fix<'a>(p: &'a V, j: &V, owner: &str) -> Option<&'a V> {
    jobs(p).find(|old| Gate::read(old) == Gate::Rebase && sent_fix(old, j, owner))
}

fn requested(p: &V, j: &V, owner: &str) -> bool {
    match Gate::read(j) {
        Gate::Rebase => {
            prior_rebase_fix(p, j, owner).is_some()
                || rebase::requests(p).any(|old| sent(old, j, owner))
        }
        // Auto rebase guidance includes CI. A CI-only request never
        // instructs the owner to rewrite a branch.
        Gate::CiFailed => {
            prior_rebase_fix(p, j, owner).is_some()
                || jobs(p).any(|old| Gate::read(old) == Gate::CiFailed && sent_fix(old, j, owner))
        }
        Gate::Assertion => {
            jobs(p).any(|old| Gate::read(old) == Gate::Assertion && sent_fix(old, j, owner))
        }
        Gate::Approval
        | Gate::Protection
        | Gate::Timeout
        | Gate::Pending
        | Gate::Error
        | Gate::Unknown
        | Gate::Offline
        | Gate::BaseMoved
        | Gate::Interrupted
        | Gate::Blocked => false,
    }
}

pub fn enqueue(p: &mut V, key: &str) {
    let job = &p["reviews"][key];
    if job["feedback"].is_object() && (!confirmed_merge(job) || lead_notice(job)) {
        return;
    }
    let mut entries = job["feedback"]
        .as_object()
        .cloned()
        .map(V::Object)
        .unwrap_or_else(|| json!({}));
    for id in list(&job["owners"]) {
        // On a remote-only merge the lead can own the PR. The daemon sends
        // the lead's single merge notice below, never a second owner delivery.
        if remote(job) && id == &job["lead"] {
            continue;
        }
        let owner = string(id);
        if entries[owner].is_object() {
            continue;
        }
        if needs_fix(job) && requested(p, job, owner) {
            entries[owner] =
                json!({"state":"duplicate","reason":"Check prior request for this revision"});
            continue;
        }
        let task = db::task(p, owner).unwrap_or(&V::Null);
        let thread = if ci_fix(job) {
            &job["recipients"][owner]
        } else {
            job["recipients"]
                .get(owner)
                .unwrap_or(&task["main_agent"]["thread"])
        };
        entries[owner] = json!({"state":"pending","name":task["name"],
            "thread":thread,"reason":"awaiting delivery","since":now()});
    }
    if confirmed_merge(job) {
        // Keep the original receipt authoritative even after a restart or
        // lead change. Never copy an uncertain attempt into another queue.
        entries[LEAD] = match jobs(p).find(|other| {
            lead_notice(other)
                && other["commit"] == job["commit"]
                && other["feedback"][LEAD]["state"] != "duplicate"
        }) {
            Some(first) => {
                json!({"state":"duplicate", "reason":format!("see {}",string(&first["id"]))})
            }
            None => json!({"state":"pending", "reason":"awaiting delivery"}),
        };
    }
    p["reviews"][key]["feedback"] = entries;
}

fn entries(job: &V) -> impl Iterator<Item = (&String, &V)> {
    job["feedback"].as_object().into_iter().flatten()
}
#[derive(PartialEq)]
pub(super) enum Receipt {
    Pending,
    Checking,
    Received,
    Unusable,
}
pub(super) fn receipt(entry: &V) -> Receipt {
    match string(&entry["state"]) {
        "pending" => Receipt::Pending,
        "checking" | "submitted" | "unknown" => Receipt::Checking,
        "verified received" => Receipt::Received,
        _ => Receipt::Unusable,
    }
}
fn outstanding(job: &V, entry: &V) -> bool {
    match receipt(entry) {
        Receipt::Pending => incidents::decision(entry).is_none(),
        Receipt::Checking => {
            // Archive prior fix attempts, but still observe any planning notice
            // reserved after the external merge.
            match serde_json::from_value(entry["purpose"].clone()) {
                Ok(Purpose::Planning) => true,
                Ok(Purpose::AutoFix | Purpose::Notice) | Err(_) => !auto::externally_merged(job),
            }
        }
        Receipt::Received | Receipt::Unusable => false,
    }
}
pub fn pending(job: &V) -> bool {
    entries(job).any(|(_, e)| outstanding(job, e))
}

pub fn lead_pending(job: &V) -> bool {
    lead_notice(job) && outstanding(job, &job["feedback"][LEAD])
}

// Keep the original receipt visible even when the PR has left the open list.
pub fn unresolved_lead(job: &V) -> bool {
    lead_notice(job)
        && !matches!(
            string(&job["feedback"][LEAD]["state"]),
            "verified received" | "duplicate"
        )
}

pub fn attention(job: &V) -> bool {
    entries(job).any(|(id, e)| {
        (!incidents::closed(job) || id == LEAD)
            && incidents::decision(e).is_none()
            && matches!(
                string(&e["state"]),
                "receipt unavailable" | "draft_possible" | "unknown" | "submitted"
            )
    })
}

fn block_reason(e: &V) -> Option<&str> {
    match string(&e["state"]) {
        "pending" => e["reason"].as_str().filter(|r| *r != "awaiting delivery"),
        "submitted" | "unknown" | "draft_possible" | "receipt unavailable" => {
            Some(string(&e["state"]))
        }
        _ => None,
    }
}

pub(super) fn blocked(recipient: &str, e: &V, width: usize) -> Option<String> {
    if incidents::decision(e).is_some() {
        return None;
    }
    let reason = block_reason(e)?;
    let (reason, action) = match reason {
        "side chat" if recipient == LEAD => (reason, "Resume lead without /btw"),
        "side chat" => ("side chat", "Return to main (⌃/)"),
        "existing draft" => (reason, "Finish draft"),
        "busy or needs input" | "needs input" => (reason, "Check prompt"),
        "likely whitespace draft" => (reason, "Check and remove stray spaces"),
        "ambiguous prompt" | "unverified cursor" => (reason, "Check cursor and save draft"),
        "unsupported layout" => (reason, "Check pane size and prompt"),
        "prompt changed" | "prompt or writer changed" => (reason, "Check draft"),
        "submitted" | "unknown" | "draft_possible" | "receipt unavailable" => {
            (reason, "Check thread, don't resend")
        }
        r if r.starts_with("Task may wrap") => ("pane too narrow", "Widen pane"),
        _ => (reason, "Check main agent"),
    };
    let age = (now() - e["since"].as_f64().unwrap_or_else(now)) as u64;
    let name = if to_lead(recipient) {
        "Lead"
    } else {
        e["name"].as_str().unwrap_or(recipient)
    };
    let mut detail = format!(" · {reason} · {}m{:02}s · {action}", age / 60, age % 60);
    if composer::cells(&detail) + 8 > width {
        detail = format!(" · {reason} · {action}");
    }
    if composer::cells(&detail) + 8 > width {
        let short = match reason {
            "likely whitespace draft" => "Check spaces",
            "ambiguous prompt" | "unverified cursor" => "Check cursor",
            "side chat" => "Check main",
            "submitted" | "unknown" | "draft_possible" | "receipt unavailable" => "Don't resend",
            _ => action,
        };
        detail = format!(" · {short}");
    }
    let space = width.saturating_sub(composer::cells(&detail)).max(1);
    Some(crate::terminal::clip(
        &format!("{}{detail}", crate::terminal::clip(name, space)),
        width,
    ))
}

// A delayed lead alert must not hide the owner that can unblock Auto.
pub(super) fn owner_blocker(job: &V, width: usize) -> Option<String> {
    let [id] = list(&job["owners"]) else {
        return None;
    };
    let id = id.as_str()?;
    let entry = &job["feedback"][id];
    blocked(id, entry, width).filter(|_| entry["state"] == "pending")
}

pub fn warning(job: &V, width: usize) -> Option<String> {
    let number = string(&job["url"]).rsplit('/').next()?;
    let prefix = if width < 48 {
        format!("#{number} ")
    } else {
        format!("#{number} blocked · ")
    };
    if auto::fixing(job) {
        if let Some(line) = owner_blocker(job, width.saturating_sub(composer::cells(&prefix))) {
            return Some(crate::terminal::clip(&format!("{prefix}{line}"), width));
        }
    }
    let space = width.saturating_sub(composer::cells(&prefix));
    let line = entries(job)
        .filter(|(id, _)| !incidents::closed(job) || *id == LEAD)
        .find_map(|(id, e)| blocked(id, e, space))?;
    Some(format!("{prefix}{line}"))
}

// One persistent reservation per PR while any actionable report lacks receipt.
// A resolved anchor can still cover a newer missed report on another head.
// Older daemons retired an unsent alert when a newer review appeared.
// A reservation or possible write must never return to the paste queue.
fn can_alert(job: &V) -> bool {
    let alert = &job["feedback"][ALERT];
    alert.is_null()
        || (alert["state"] == "superseded"
            && alert["delivery_id"].is_null()
            && alert["closed"] != true
            && incidents::missed(job))
}

fn live_alert(job: &V) -> bool {
    let alert = &job["feedback"][ALERT];
    alert.is_object() && alert["closed"] != true && alert["state"] != "superseded"
}

// The receipt can live on an already acknowledged report. Decide its
// lifetime from the whole PR, independently of where the receipt is stored.
// Closing the PR suspends outstanding findings. Only resolution or a merge
// ends their coverage. An unsent alert can still be retired immediately.
pub(super) fn close_alerts(p: &mut V) {
    let inactive: Vec<_> = jobs(p)
        .filter(|anchor| live_alert(anchor))
        .filter_map(|anchor| {
            let mut suspended = false;
            for job in jobs(p).filter(|j| incidents::same_pr(anchor, j)) {
                if due(job, false) {
                    return None;
                }
                suspended |= incidents::suspended(job);
            }
            Some((string(&anchor["id"]).to_owned(), suspended))
        })
        .collect();
    for (key, suspended) in inactive {
        let alert = &mut p["reviews"][key]["feedback"][ALERT];
        if !suspended {
            alert["closed"] = json!(true);
        }
        if alert["state"] == "pending" {
            alert["state"] = json!("superseded");
        }
    }
}

fn needs_alert(p: &V, job: &V) -> bool {
    let group = || jobs(p).filter(|j| incidents::same_pr(j, job));
    if let Some(anchor) = group().find(|j| live_alert(j)) {
        return anchor["id"] == job["id"] && group().any(|j| due(j, false));
    }
    group()
        .find(|j| can_alert(j) && due(j, true))
        .is_some_and(|j| j["id"] == job["id"])
}

pub fn work(p: &V) -> bool {
    all(p).any(pending) || jobs(p).any(|j| due(j, true) && can_alert(j) && needs_alert(p, j))
}

fn due(job: &V, wait: bool) -> bool {
    // Blocked-review alerts link to reviews and must never send an
    // owner-only rebase instruction to the lead.
    if string(&job["id"]).starts_with("rb-") {
        return false;
    }
    let time = now();
    let near_timeout = auto::fixing(job)
        && job["auto"]["until"]
            .as_f64()
            .is_some_and(|end| end - time <= 120.);
    if incidents::actionable(job) {
        return incidents::open(job).any(|(_, e)| {
            !delivered_verdict(e)
                && (!wait
                    || near_timeout
                    || !matches!(string(&e["state"]), "pending" | "checking" | "submitted")
                    || e["since"]
                        .as_f64()
                        .is_some_and(|since| time - since >= 120.))
        });
    }
    !lead_notice(job)
        && entries(job).any(|(id, e)| {
            !to_lead(id)
                && outstanding(job, e)
                && block_reason(e).is_some()
                && (near_timeout
                    || e["since"]
                        .as_f64()
                        .is_some_and(|since| time - since >= 120.))
        })
}

pub fn summary(job: &V) -> impl Iterator<Item = String> + '_ {
    entries(job).map(|(recipient, e)| {
        if incidents::closed(job) && !to_lead(recipient) {
            return format!(
                "{} · {} · PR no longer open",
                e["name"].as_str().unwrap_or(recipient),
                string(&e["state"])
            );
        }
        if let Some(line) = blocked(recipient, e, usize::MAX) {
            return line;
        }
        let name = if to_lead(recipient) {
            "Lead notification"
        } else {
            e["name"].as_str().unwrap_or(recipient)
        };
        let suffix = match incidents::decision(e) {
            Some(incidents::Decision::Acknowledged) => " · acknowledged",
            Some(incidents::Decision::Dismissed) => " · dismissed",
            None if incidents::requests(job).any(|(owner, _)| owner == recipient) => {
                " · awaiting acknowledgment"
            }
            None => "",
        };
        let detail = if e["state"] == "verified received" && !delivered_verdict(e) {
            "planning receipt only"
        } else {
            string(&e["state"])
        };
        format!("{name} · {detail}{suffix}")
    })
}

pub fn lines(job: &V) -> impl Iterator<Item = String> + '_ {
    entries(job).map(|(recipient, e)| {
        let label = if to_lead(recipient) {
            "Lead notification"
        } else if matches!(Purpose::deserialize(&e["purpose"]), Ok(Purpose::Planning)) {
            "Planning"
        } else {
            "Feedback"
        };
        let duration = e["delivery_ms"]
            .as_u64()
            .filter(|n| *n <= 3_600_000)
            .map(|ms| format!("delivery {ms} ms"))
            .unwrap_or_default();
        [
            label,
            string(&e["name"]),
            string(&e["state"]),
            string(&e["reason"]),
            string(&e["delivery_id"]),
            &duration,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
    })
}

fn request(sid: &str, targets: V) -> App<V> {
    if !yes(&targets) {
        return Ok(json!({}));
    }
    let args = json!({"sid":sid,"targets":targets});
    let result = checked(
        Command::new("rex").args([
            "do",
            "-s",
            sid,
            "-e",
            include_str!("feedback.lua"),
            "--args",
            "-",
            "--json",
        ]),
        Some(&args.to_string()),
        10,
    )?;
    Ok(serde_json::from_str(&result)?)
}

fn snapshot(sid: &str, targets: V, entering: bool) -> App<V> {
    let mut panes = request(sid, targets)?;
    // Discover writers only for viable prompts or bounded cleanup candidates.
    if let Some(map) = panes.as_object_mut() {
        for pane in map.values_mut().filter(|p| yes(&p["codex"])) {
            use composer::Frame;
            let screen = string(&pane["screen"]);
            if composer::side_hint(screen) == composer::SideHint::Side {
                *pane = json!({"blocked":"side chat"});
                continue;
            }
            let frame = composer::inspect(screen);
            let noise = (!entering)
                .then(|| composer::noise(screen, &frame))
                .flatten();
            let reason = match frame {
                Frame::Prompt(prompt) if entering || prompt[0] == "" => {
                    pane["prompt"] = prompt;
                    continue;
                }
                Frame::Prompt(_) => "existing draft",
                Frame::Spaces(_) => "likely whitespace draft",
                Frame::Ambiguous => "ambiguous prompt",
                Frame::Dialog => "needs input",
                Frame::Unsupported => "unsupported layout",
            };
            if let Some(count) = noise {
                pane["erase_count"] = json!(count);
                pane["blocked"] = json!(reason);
            } else {
                *pane = json!({"blocked":reason});
            }
        }
        // One ps and one lsof -p pid,... for all eligible panes, with a
        // second batch only for incomplete writer evidence on macOS.
        routing::input_candidates(map.values_mut())?;
        for pane in map.values_mut().filter(|p| yes(&p["side_chat"])) {
            if composer::side_hint(string(&pane["screen"])) != composer::SideHint::Main {
                *pane = json!({"blocked":"side chat"});
            }
        }
    }
    Ok(panes)
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Purpose {
    AutoFix,
    Planning,
    Notice,
}

// A receipt verifies the content actually sent. A planning-only pointer
// cannot establish delivery of outstanding findings from the same report.
pub(super) fn delivered_verdict(entry: &V) -> bool {
    entry["state"] == "verified received"
        && match Purpose::deserialize(&entry["purpose"]) {
            Ok(Purpose::AutoFix | Purpose::Notice) => true,
            Ok(Purpose::Planning) => false,
            Err(_) => entry["purpose"].is_null() && !yes(&entry["planning"]),
        }
}

struct Send {
    purpose: Purpose,
    review: String,
    recipient: String,
    block: String,
    _guard: File,
    pane: V,
    evidence: V,
    paste: String,
    planning: backlog::Reminders,
    attempt: delivery::Attempt,
}

fn verify_owner(job: &V, recipient: &str, task: &V, pane: &V) -> App<()> {
    let main = &task["main_agent"];
    if !yes(&main["thread"])
        || pane["thread"] != main["thread"]
        || pane["id"] != main["block"]
        || pane["window"] != task["window"]
        || (!to_lead(recipient) && pane["thread"] == job["agent"]["thread"])
    {
        return Err("recipient unavailable or writer unverified".into());
    }
    Ok(())
}

fn prepare(p: &V, job: &V, recipient: &str, task: &V, pane: &V) -> App<Send> {
    if let Some(reason) = pane["blocked"].as_str() {
        return Err(reason.to_owned().into());
    }
    // Existing merge and intervention notices retain the stricter lead policy.
    if recipient == LEAD && yes(&pane["side_chat"]) {
        return Err("side chat".into());
    }
    let main = &task["main_agent"];
    verify_owner(job, recipient, task, pane)?;
    let block = field(main, "block")?.to_owned();
    let guard = routing::pane_lock(&block)?;
    let initial = pane["prompt"].clone();
    if initial[0] != "" {
        return Err("existing draft".into());
    }
    let review = db::key(&job["id"])?;
    let mut purpose = Purpose::Notice;
    let mut planning = vec![];
    let text = if review.starts_with("rb-") {
        let (_, _, number) = github::coordinates(field(job, "url")?)?;
        let trigger = if let Some(url) = job["trigger"]["url"].as_str() {
            format!("#{} merged → ", github::coordinates(url)?.2)
        } else {
            String::new()
        };
        format!("{trigger}#{number} · Run rex-project rebase {review} and follow it.")
    } else if to_lead(recipient) {
        let (_, _, number) = github::coordinates(field(job, "url")?)?;
        if recipient == ALERT {
            format!("#{number} feedback blocked · rex-project reviews {review} · Do not resend.")
        } else if confirmed_merge(job) {
            let sha = &field(job, "commit")?[..7];
            format!("#{number} merged {sha} · rex-project reviews {review} · Follow lead steps.")
        } else if job["escalated"] == true {
            format!("#{number} finding needs a decision · rex-project reviews {review}")
        } else {
            format!("#{number} auto-merge stopped · rex-project reviews {review} · Check report.")
        }
    } else if job["escalated"] == true {
        format!("rex-project reviews {review} · Await lead decision. No push.")
    } else {
        // The report and the receipt share these references. Width may
        // shorten the prompt, never drop a finding from the handoff.
        planning = backlog::reminders(p, job, recipient);
        let info = (
            "Read only.",
            "Plan only.",
            "Triage backlog only. No push or review.",
        );
        let (verdict, compact, expanded) = if auto::externally_merged(job) {
            purpose = Purpose::Planning;
            (
                "Read only.",
                "Plan only.",
                "Merged. Triage backlog only. No push.",
            )
        } else if intent(p, job, recipient) == Intent::Planning {
            purpose = Purpose::Planning;
            info
        } else if auto::fixing(job) {
            purpose = Purpose::AutoFix;
            (
                "Fix root cause, test, push. See signal.",
                "Fix, test, push, signal. Plan backlog.",
                "Fix, test, push, signal. Triage backlog.",
            )
        } else {
            match owner_action(job) {
                Feedback::Fix => (
                    "Fix root cause, test, push. No merge.",
                    "Fix, test, push. Plan work. No merge.",
                    "Fix blockers, test, push. Triage backlog.",
                ),
                Feedback::Diagnose => (
                    "Report evidence only. No edits/push/merge.",
                    "Report evidence. Plan only. No push.",
                    "Report evidence. Triage backlog. No push.",
                ),
                Feedback::Inform => {
                    if !planning.is_empty() {
                        purpose = Purpose::Planning;
                    }
                    info
                }
                Feedback::None => return Err("No owner feedback".into()),
            }
        };
        let notice = |action| format!("rex-project reviews {review} · {action}");
        if planning.is_empty() {
            notice(verdict)
        } else if composer::delivery(&json!({"initial":initial,"dry":true}))?["capacity"]
            .as_u64()
            .is_some_and(|capacity| composer::cells(&notice(expanded)) as u64 <= capacity)
        {
            notice(expanded)
        } else {
            notice(compact)
        }
    };
    let evidence = json!({"initial":initial,"text":text,"width":composer::cells(&text),"printable":printable(&text)});
    let paste = field(&composer::delivery(&evidence)?, "paste")?.to_owned();
    let attempt = delivery::Attempt::new(pane, &text, None)?;
    Ok(Send {
        purpose,
        review: review.to_owned(),
        recipient: recipient.to_owned(),
        block,
        _guard: guard,
        pane: pane.clone(),
        evidence,
        paste,
        planning,
        attempt,
    })
}

#[derive(PartialEq)]
enum Intent {
    Verdict,
    Planning,
    Superseded,
}

pub(super) fn replacement<'a>(p: &'a V, job: &V) -> Option<&'a V> {
    jobs(p)
        .rev()
        .take_while(|j| j["id"] != job["id"])
        .find(|j| {
            string(&j["url"]).eq_ignore_ascii_case(string(&job["url"]))
                && match owner_action(j) {
                    Feedback::Fix | Feedback::Inform => true,
                    Feedback::Diagnose => {
                        outcome(job).is_some_and(|o| o.feedback() == Feedback::Diagnose)
                    }
                    Feedback::None => false,
                }
        })
}

// Only a later verdict replaces a fix. A pending owner notice can carry
// older findings. Without one, strip all authority from the old prompt.
fn intent(p: &V, job: &V, recipient: &str) -> Intent {
    if to_lead(recipient) {
        return if recipient == ALERT && !needs_alert(p, job) {
            Intent::Superseded
        } else {
            Intent::Verdict
        };
    }
    if string(&job["id"]).starts_with("rb-") {
        return Intent::Verdict;
    }
    if (incidents::closed(job) && !auto::externally_merged(job))
        || incidents::decision(&job["feedback"][recipient]).is_some()
    {
        return Intent::Superseded;
    }
    if ci_fix(job) && latest(p, string(&job["url"])) != Some(job) {
        return Intent::Superseded;
    }
    let later = replacement(p, job);
    if later.is_none() && !auto::externally_merged(job) {
        return Intent::Verdict;
    }
    if let Some(next) = later {
        if next["escalated"] == true
            || (next["feedback"][recipient]["state"] == "pending"
                && eligible(p, string(&next["id"]), recipient).is_some())
        {
            return Intent::Superseded;
        }
    }
    if job["escalated"] != true
        && eligible(p, string(&job["id"]), recipient).is_some()
        && !backlog::reminders(p, job, recipient).is_empty()
    {
        Intent::Planning
    } else {
        Intent::Superseded
    }
}

fn unchanged(p: &V, current: &V, key: &str, recipient: &str) -> bool {
    let before = &p[collection(key)][key];
    let live = &current[collection(key)][key];
    if key.starts_with("rb-") {
        return [
            "state",
            "url",
            "head",
            "base",
            "base_oid",
            "recipient",
            "owners",
            "review_id",
        ]
        .iter()
        .all(|k| before[*k] == live[*k])
            && eligible(current, key, recipient)
                .is_some_and(|t| Some(t) == eligible(p, key, recipient));
    }
    let action = intent(current, live, recipient);
    action != Intent::Superseded
        && action == intent(p, before, recipient)
        && before["escalated"] == live["escalated"]
        && before["state"] == live["state"]
        && eligible(current, key, recipient) == eligible(p, key, recipient)
        && (to_lead(recipient)
            || backlog::reminders(current, live, recipient)
                == backlog::reminders(p, before, recipient))
}

pub(super) fn eligible<'a>(p: &'a V, key: &str, recipient: &str) -> Option<&'a V> {
    let job = &p[collection(key)][key];
    if job["project"] != p["id"] || job["id"] != key {
        return None;
    }
    if to_lead(recipient) {
        let lead = db::leader(p);
        let main = &lead["main_agent"];
        return ((if recipient == ALERT {
            needs_alert(p, job)
        } else {
            lead_notice(job)
        }) && !yes(&lead["detached"])
            && !yes(&main["starting"])
            && yes(&main["thread"])
            && main["thread"] != job["thread"]
            && list(&p["tasks"])
                .iter()
                .filter(|t| yes(&t["lead"]) && !yes(&t["finished"]))
                .count()
                == 1)
            .then_some(lead);
    }
    let t = db::task(p, recipient).ok()?;
    let thread = &job["feedback"][recipient]["thread"];
    (t["id"] == recipient
        && list(&job["owners"]).contains(&t["id"])
        && if key.starts_with("rb-") {
            rebase::deliverable(job) && rebase::allowed(p, job) && rebase::owns(job, t)
        } else {
            auto::externally_merged(job)
                || owner_action(job) != Feedback::None
                    && (job["auto"].is_null() || confirmed_merge(job) || auto::deliverable(p, job))
        }
        && !yes(&t["finished"])
        && !yes(&t["lead"])
        && !yes(&t["detached"])
        && yes(thread)
        && t["main_agent"]["thread"] == *thread
        && thread != &job["agent"]["thread"]
        && thread != &db::leader(p)["main_agent"]["thread"]
        && thread != &job["thread"])
        .then_some(t)
}

fn reconcile(entry: &mut V) {
    let state = delivery::history(Some(string(&entry["delivery_id"])))
        .ok()
        .map(|v| v["status"].clone())
        .unwrap_or(json!("receipt unavailable"));
    if state == "verified received" {
        if let Some(ms) = timing::elapsed(&entry["since"], now()) {
            entry["delivery_ms"] = json!(ms);
        }
    }
    entry["state"] = state;
}

fn protect_input(key: &str, recipient: &str, next: &mut V) {
    // A later short prefix may be the owner editing a draft
    // or typing between our initial snapshot and paste.
    if !key.starts_with("rb-")
        && !to_lead(recipient)
        && next["state"] == "pending"
        && matches!(
            string(&next["reason"]),
            "existing draft"
                | "likely whitespace draft"
                | "ambiguous prompt"
                | "needs input"
                | "prompt changed"
                | "prompt or writer changed"
        )
    {
        next["checked_input"] = json!(true);
    }
}

// Coalesce changes to the shared registry. A changed recipient, verdict or
// session invalidates the batch before any input is attempted.
fn commit(p: &V, updates: &V) -> App<()> {
    if !yes(updates) {
        return Ok(());
    }
    db::edit(|data| {
        let current = db::current(data, field(p, "id")?)?;
        if current["sid"] != p["sid"] {
            return Err("Review changed".into());
        }
        for (key, map) in updates.as_object().unwrap() {
            let job = &current[collection(key)][key];
            if job != &p[collection(key)][key] {
                return Err("Review changed".into());
            }
            for (recipient, entry) in map.as_object().unwrap() {
                if entry["state"] == "checking" && !unchanged(p, current, key, recipient) {
                    return Err("Recipient changed".into());
                }
                let mut next = entry.clone();
                protect_input(key, recipient, &mut next);
                if next["since"].is_null() {
                    next["since"] = json!(now());
                }
                current[collection(key)][key]["feedback"][recipient] = next;
            }
        }
        close_alerts(current);
        Ok(())
    })
}

// Only read-only live checks run off the daemon thread. Consume each
// result once, alongside a fresh registry and pane snapshot.
struct Evidence {
    session: V,
    request: V,
    task: V,
    valid: bool,
    finished: Instant,
}

impl Evidence {
    fn matches(&self, p: &V, job: &V, task: &V) -> bool {
        self.session == p["sid"]
            && self.request == *job
            && self.task == *task
            && self.finished.elapsed() < Duration::from_secs(5)
    }
}

#[test]
fn delayed_evidence_requires_the_same_session_request_and_recipient() {
    let p = json!({"sid":"session"});
    let job = json!({"head":"a","base":"main","base_oid":"b","state":"Requested"});
    let task = json!({"main_agent":{"thread":"owner","block":"pane"}});
    let mut evidence = Evidence {
        session: p["sid"].clone(),
        request: job.clone(),
        task: task.clone(),
        valid: true,
        finished: Instant::now(),
    };
    assert!(evidence.matches(&p, &job, &task));
    assert!(!evidence.matches(&json!({"sid":"other"}), &job, &task));
    for field in ["head", "base", "base_oid", "state"] {
        let mut changed = job.clone();
        changed[field] = json!("changed");
        assert!(!evidence.matches(&p, &changed, &task));
    }
    for field in ["thread", "block"] {
        let mut changed = task.clone();
        changed["main_agent"][field] = json!("other");
        assert!(!evidence.matches(&p, &job, &changed));
    }
    evidence.finished -= Duration::from_secs(6);
    assert!(!evidence.matches(&p, &job, &task));
}

#[derive(Default)]
pub struct Rechecks {
    running: HashMap<String, Option<background::Job<Evidence>>>,
    failed: HashMap<String, Instant>,
}

impl Rechecks {
    pub fn busy(&self) -> bool {
        !self.running.is_empty()
    }

    fn completed(&mut self) -> App<HashMap<String, Evidence>> {
        // Polling other workers must not turn a failed GitHub check into
        // a new request every half second.
        self.failed
            .retain(|_, at| at.elapsed() < Duration::from_secs(10));
        let mut results = HashMap::new();
        for (key, slot) in &mut self.running {
            if let Some(result) = background::Job::poll(slot)? {
                results.insert(key.clone(), result);
            }
        }
        self.running.retain(|_, slot| slot.is_some());
        Ok(results)
    }

    fn start(&mut self, p: &V, key: &str, task: &V) {
        const LIMIT: usize = 3;
        if self.running.len() >= LIMIT || self.running.contains_key(key) {
            return;
        }
        let snapshot = p.clone();
        let task = task.clone();
        let request = p["rebases"][key].clone();
        let check = background::Job::start(move || Evidence {
            valid: rebase::current(&snapshot, &request),
            finished: Instant::now(),
            session: snapshot["sid"].clone(),
            request,
            task,
        });
        self.running.insert(key.to_owned(), Some(check));
    }
}

// Detect activity during the quiet interval without reading or making
// a policy decision based on the previous conversation.
fn rollout_size(pane: &V) -> Option<u64> {
    Some(std::fs::metadata(pane["path"].as_str()?).ok()?.len())
}

struct Correction<'a> {
    key: &'a str,
    recipient: &'a str,
    pane: &'a V,
    offset: u64,
    _guard: File,
}

#[derive(Clone, Copy)]
enum Probe {
    Home,
    End,
    Erase,
}

// Padding can hide spaces to the right of a stationary cursor. Require
// an observed move to column 3 and back to the original column via End.
// No write is retried, even if Rex loses its reply. Only a fresh pending
// pass may paste after independently verifying the empty placeholder.
fn recover(p: &V, corrections: &[Correction<'_>]) -> App<()> {
    let sid = field(p, "sid")?;
    let mut active = corrections.iter().collect::<Vec<_>>();
    for step in [Probe::Home, Probe::End, Probe::Erase] {
        if active.is_empty() {
            break;
        }
        let mut targets = json!({});
        for c in &active {
            targets[field(c.pane, "id")?] = json!({"window":c.pane["window"]});
        }
        std::thread::sleep(Duration::from_millis(match step {
            Probe::Home => 1200,
            Probe::End | Probe::Erase => 150,
        }));
        // Home temporarily places the cursor inside a draft. Verify the
        // exact expected VT and live writer instead of relaxing inspect().
        let mut panes = request(sid, targets)?;
        if let Some(map) = panes.as_object_mut() {
            routing::input_candidates(map.values_mut())?;
        }
        let data = db::data()?;
        let current = &data[field(p, "id")?];
        let mut writes = json!({});
        for c in &active {
            let pane = c.pane;
            let block = field(pane, "id")?;
            let job = &current["reviews"][c.key];
            let original = &p["reviews"][c.key];
            let entry = &job["feedback"][c.recipient];
            let mut expected = pane.clone();
            remove(&mut expected, "erase_count");
            remove(&mut expected, "blocked");
            if matches!(step, Probe::End) {
                expected["screen"] =
                    json!(composer::at_start(field(pane, "screen")?).ok_or("Missing cursor")?);
            }
            if panes[block] != expected
                || current["sid"] != p["sid"]
                || job["auto"]["step"] != original["auto"]["step"]
                || job["commit"] != original["commit"]
                || entry["state"] != "pending"
                || !entry["delivery_id"].is_null()
                || entry["checked_input"] != true
                || entry["cursor_probe"] != true
                || entry["thread"] != pane["thread"]
                || !unchanged(p, current, c.key, c.recipient)
                || rollout_size(pane) != Some(c.offset)
            {
                continue;
            }
            let input = match step {
                Probe::Home => "\x1b[H".to_owned(),
                Probe::End => "\x1b[F".to_owned(),
                Probe::Erase => {
                    let count = pane["erase_count"]
                        .as_u64()
                        .filter(|&n| n > 0 && n <= string(&pane["screen"]).len() as u64)
                        .ok_or("Invalid input count")?;
                    "\x7f".repeat(count as usize)
                }
            };
            writes[block] = json!({"pid":pane["pid"],"terminal":pane["terminal"],
                "screen":expected["screen"],"window":pane["window"],"data":input});
        }
        let result = request(sid, writes)?;
        active.retain(|c| result[string(&c.pane["id"])]["written"] == true);
    }
    Ok(())
}

// A newly reserved batch needs a prompt receipt check even if a recipient
// just became ready after a long backoff.
pub fn drain(p: &V, checks: &mut Rechecks) -> App<bool> {
    let results = checks.completed()?;
    let sid = field(p, "sid")?;
    let mut targets = json!({});
    let mut updates = json!({});
    let mut candidates = HashMap::new();
    let mut alert_queued = false;
    for job in all(p) {
        let key = field(job, "id")?;
        if !key.starts_with("rb-") && can_alert(job) && due(job, true) && needs_alert(p, job) {
            alert_queued = true;
            updates[key][ALERT] =
                json!({"state":"pending","reason":"awaiting delivery","since":now()});
        }
        for (recipient, entry) in entries(job).filter(|(_, e)| outstanding(job, e)) {
            let mut next = entry.clone();
            if entry["state"] != "pending" {
                reconcile(&mut next);
                // A missing history file is not new evidence about a recorded
                // attempt. The external-merge observation can race this drain.
                if auto::fixing(job)
                    && next["state"] == "receipt unavailable"
                    && matches!(string(&entry["state"]), "unknown" | "submitted")
                {
                    continue;
                }
            } else if intent(p, job, recipient) == Intent::Superseded {
                next["state"] = json!("superseded");
            } else if key.starts_with("rb-") && uncertain_for_url(p, string(&job["url"])).is_some()
            {
                next["reason"] = json!("Verify merge on GitHub");
            } else if let Some(t) = eligible(p, key, recipient) {
                if checks.running.contains_key(key) || checks.failed.contains_key(key) {
                    continue;
                }
                let block = string(&t["main_agent"]["block"]);
                if !block.is_empty() && yes(&t["window"]) && targets[block].is_null() {
                    targets[block] = json!({"window":t["window"]});
                    candidates.insert(block, (key, recipient, t));
                    continue;
                }
                next["reason"] = json!("recipient offline or another message pending");
            } else if to_lead(recipient) {
                next["reason"] = json!("no verified project lead");
            } else {
                next["reason"] = json!("owner unavailable or changed");
            }
            if next != *entry || entry["since"].is_null() {
                updates[key][recipient] = next
            }
        }
    }
    let panes = snapshot(sid, targets, false)?;
    let mut batch = vec![];
    let mut corrections = vec![];
    for (block, (key, recipient, t)) in candidates {
        let job = &p[collection(key)][key];
        let entry = &job["feedback"][recipient];
        let mut next = entry.clone();
        if key.starts_with("rb-") && !yes(&panes[block]["blocked"]) {
            let Some(result) = results.get(key).filter(|r| r.matches(p, job, t)) else {
                checks.start(p, key, t);
                continue;
            };
            if !result.valid {
                checks.failed.insert(key.to_owned(), result.finished);
                next["reason"] = json!("Recheck failed · waiting for a fresh scan");
                updates[key][recipient] = next;
                continue;
            }
        }
        if !to_lead(recipient)
            && !key.starts_with("rb-")
            && intent(p, job, recipient) == Intent::Verdict
            && needs_fix(job)
            && (ci_fix(job) || auto::fixing(job))
            && !yes(&panes[block]["blocked"])
        {
            let target = merge_target(job);
            let Ok(pr) = github::observe(job) else {
                next["reason"] = json!("Waiting for GitHub to verify revision");
                updates[key][recipient] = next;
                continue;
            };
            // A reviewer may return findings after the same base branch advanced.
            // Bind delivery to the tip observed when those findings were accepted.
            let base_oid = target
                .get("advanced_base_oid")
                .unwrap_or(&target["base_oid"]);
            let stale = github::revision(&pr) != (&target["head"], &target["base"], base_oid);
            let cleared = match Gate::read(job) {
                Gate::CiFailed => stale || !ci::confirmed_failure(job, &pr),
                Gate::Rebase => !matches!(
                    rebase::status(&pr),
                    rebase::Mergeability::Conflict | rebase::Mergeability::Behind
                ),
                Gate::Approval
                | Gate::Protection
                | Gate::Interrupted
                | Gate::Unknown
                | Gate::Error
                | Gate::Offline
                | Gate::Timeout
                | Gate::BaseMoved
                | Gate::Blocked
                | Gate::Pending
                | Gate::Assertion => false,
            };
            if stale || cleared {
                if stale || ci_fix(job) && github::ci(&pr) == Some("SUCCESS") {
                    next["state"] = json!("superseded");
                }
                next["reason"] = json!("Revision or checks changed");
                updates[key][recipient] = next;
                continue;
            }
        }
        match prepare(p, job, recipient, t, &panes[block]) {
            Ok(send) => {
                remove(&mut next, "reason");
                remove(&mut next, "cursor_probe");
                if to_lead(recipient) {
                    next["name"] = t["name"].clone();
                    next["thread"] = t["main_agent"]["thread"].clone();
                } else {
                    next["purpose"] = json!(send.purpose);
                    next["planning"] = json!(send.planning);
                }
                extend(
                    &mut next,
                    json!({"state":"checking","delivery_id":send.attempt.key}),
                );
                batch.push(send);
            }
            Err(e) => {
                next["reason"] = json!(e.to_string());
                let pane = &panes[block];
                // A hidden suffix can make a formerly eligible prefix look
                // like an ordinary draft once End reveals its true length.
                if entry["cursor_probe"] == true
                    && matches!(
                        string(&next["reason"]),
                        "existing draft" | "likely whitespace draft" | "ambiguous prompt"
                    )
                {
                    next["reason"] = json!("unverified cursor");
                } else if !key.starts_with("rb-")
                    && !to_lead(recipient)
                    && pane["erase_count"].is_number()
                    && entry["checked_input"].is_null()
                    && entry["delivery_id"].is_null()
                    && verify_owner(job, recipient, t, pane).is_ok()
                {
                    if let (Some(offset), Ok(guard)) =
                        (rollout_size(pane), routing::pane_lock(block))
                    {
                        next["checked_input"] = json!(true);
                        next["cursor_probe"] = json!(true);
                        corrections.push(Correction {
                            key,
                            recipient,
                            pane,
                            offset,
                            _guard: guard,
                        });
                    }
                }
            }
        }
        if next != *entry || entry["since"].is_null() {
            updates[key][recipient] = next
        }
    }
    // A recovering owner takes priority over a stale escalation. Evaluate
    // reservations and newly reconciled receipts together, before commit.
    batch.retain(|s| {
        if s.recipient != ALERT {
            return true;
        }
        let anchor = &p["reviews"][&s.review];
        let mut needed = false;
        let mut recovering = false;
        for job in jobs(p).filter(|j| incidents::same_pr(j, anchor)) {
            let mut projected = job.clone();
            extend(
                &mut projected["feedback"],
                updates[string(&job["id"])].clone(),
            );
            recovering |=
                entries(&projected).any(|(id, e)| !to_lead(id) && e["state"] == "checking");
            needed |= due(&projected, false);
        }
        if !recovering && needed {
            return true;
        }
        remove(&mut updates[&s.review], ALERT);
        false
    });
    if batch.is_empty() {
        commit(p, &updates)?;
    } else {
        write_batch(p, &mut batch, Some(updates))?;
    }
    let sent = !batch.is_empty();
    if sent {
        std::thread::sleep(Duration::from_millis(150));
        write_batch(p, &mut batch, None)?;
    }
    if !corrections.is_empty() {
        recover(p, &corrections)?;
        return Ok(true);
    }
    Ok(sent || alert_queued)
}

// Only roll back fields reserved by this attempt. In particular the owner may
// have read the report and acknowledged it while the pane was being checked.
fn release(original: &V, entry: &mut V, attempt: &str, reason: Option<V>) {
    if entry["state"] != "checking" || entry["delivery_id"] != attempt {
        return;
    }
    for key in ["state", "delivery_id", "reason"] {
        if let Some(value) = original.get(key) {
            entry[key] = value.clone();
        } else {
            remove(entry, key);
        }
    }
    if let Some(reason) = reason {
        entry["reason"] = reason;
    }
}

#[test]
fn release_preserves_concurrent_decisions() {
    let original = json!({"state":"pending","reason":"waiting","thread":"owner"});
    for decision in ["acknowledged", "dismissed"] {
        let mut current = json!({"state":"checking","delivery_id":"reserved","thread":"owner","decision":decision});
        let mut expected = original.clone();
        expected["decision"] = json!(decision);
        release(&original, &mut current, "reserved", None);
        assert_eq!(current, expected);
        assert!(!outstanding(&V::Null, &current));
    }
    for (state, id) in [
        ("submitted", "reserved"),
        ("unknown", "reserved"),
        ("checking", "other"),
    ] {
        let mut entry = json!({"state":state,"delivery_id":id});
        let saved = entry.clone();
        release(&original, &mut entry, "reserved", None);
        assert_eq!(entry, saved);
    }
}

// Reservations are committed only after the pre-paste snapshot succeeds.
// After that point only an explicit no-write result can release one.
fn write_batch(p: &V, batch: &mut Vec<Send>, mut reservations: Option<V>) -> App<()> {
    let enter = reservations.is_none();
    let sid = field(p, "sid")?;
    let mut targets = json!({});
    for send in batch.iter() {
        targets[&send.block] = json!({"window":send.pane["window"]});
    }
    let mut panes = snapshot(sid, targets.clone(), enter)?;
    if enter {
        for _ in 0..4 {
            if !batch.iter().any(|s| panes[&s.block]["prompt"][0] == "") {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
            panes = snapshot(sid, targets.clone(), true)?;
        }
    }
    batch.retain_mut(|s| {
        let pane = &panes[&s.block];
        let same = [
            "id",
            "pid",
            "window",
            "session_id",
            "thread",
            "path",
            "side_chat",
        ]
        .iter()
        .all(|k| pane[*k] == s.pane[*k]);
        if let Some(updates) = &mut reservations {
            if same && pane["prompt"] == s.evidence["initial"] {
                return true;
            }
            let mut entry = p[collection(&s.review)][&s.review]["feedback"][&s.recipient].clone();
            entry["reason"] = json!("prompt or writer changed");
            updates[&s.review][&s.recipient] = entry;
            return false;
        }
        s.evidence["rendered"] = pane["prompt"].clone();
        same && composer::delivery(&s.evidence).is_ok_and(|a| a["enter"] == true)
    });
    if let Some(updates) = reservations {
        commit(p, &updates)?;
    }
    if batch.is_empty() {
        return Ok(());
    }
    let data = db::data()?;
    let current = &data[field(p, "id")?];
    let mut writes = json!({});
    let mut released = Vec::new();
    let mut no_paste = |s: &Send, reason: Option<V>| {
        if !enter {
            released.push((
                s.review.clone(),
                s.recipient.clone(),
                s.attempt.key.clone(),
                reason,
            ));
        }
    };
    batch.retain_mut(|s| {
        let job = &current[collection(&s.review)][&s.review];
        let valid = current["sid"] == p["sid"]
            && job["commit"] == p[collection(&s.review)][&s.review]["commit"]
            && job["auto"]["step"] == p[collection(&s.review)][&s.review]["auto"]["step"]
            && job["resolution"] == p[collection(&s.review)][&s.review]["resolution"]
            && job["head"] == p[collection(&s.review)][&s.review]["head"]
            && job["base_oid"] == p[collection(&s.review)][&s.review]["base_oid"]
            && unchanged(p, current, &s.review, &s.recipient)
            && job["feedback"][&s.recipient]["delivery_id"] == s.attempt.key;
        if !valid {
            no_paste(s, None);
            return false;
        }
        let pane = &panes[&s.block];
        if s.attempt
            .transition(if enter {
                DeliveryOutcome::Unknown
            } else {
                DeliveryOutcome::DraftPossible
            })
            .is_err()
        {
            no_paste(s, None);
            return false;
        }
        writes[&s.block] = json!({"pid":pane["pid"],"terminal":pane["terminal"],
            "screen":pane["screen"],"window":pane["window"],
            "data":if enter {"\r"} else {s.paste.as_str()}});
        true
    });
    let results = request(sid, writes)?;
    batch.retain_mut(|s| {
        let result = &results[&s.block];
        if !enter && yes(&result["blocked"]) {
            no_paste(s, Some(result["blocked"].clone()));
        }
        if enter && result["written"] == true {
            let _ = s.attempt.transition(DeliveryOutcome::Submitted);
        }
        result["written"] == true
    });
    if released.is_empty() {
        return Ok(());
    }
    db::edit(|data| {
        let live = db::current(data, field(p, "id")?)?;
        if live["sid"] != p["sid"] {
            return Err("Review changed".into());
        }
        for (key, recipient, attempt, reason) in released {
            if live[collection(&key)][&key]["id"] != key {
                continue;
            }
            let job = &mut live[collection(&key)][&key];
            if job["feedback"][&recipient]["delivery_id"] != attempt {
                continue;
            }
            let retired = (incidents::closed(job) && !auto::externally_merged(job))
                || job["feedback"][&recipient]["closed"] == true;
            let entry = &mut job["feedback"][&recipient];
            release(
                &p[collection(&key)][&key]["feedback"][&recipient],
                entry,
                &attempt,
                reason,
            );
            protect_input(&key, &recipient, entry);
            if retired && entry["state"] == "pending" && recipient != LEAD {
                entry["state"] = json!("superseded");
            }
        }
        close_alerts(live);
        Ok(())
    })
}

#[test]
fn auto_reports_owner_and_space_recovery() {
    let mut job = json!({"url":"https://github.com/example/repo/pull/96",
        "owners":["owner"], "auto":{"round":1,"limit":6,"step":"Fix","seen":[],
        "until":0,"poll":0,"attempts":0}, "feedback":{
        "owner":{"state":"pending","reason":"likely whitespace draft","name":"fix-merge-conflicts"}
    }});
    job["feedback"][ALERT] = json!({"state":"pending","reason":"side chat"});
    let label = auto::label(&job).unwrap();
    assert!(label.starts_with("Auto 1/6 · fix-merge-conflicts · likely whitespace draft"));
    assert!(label.ends_with("Check and remove stray spaces"));
    for width in [28, 40, 60] {
        let line = warning(&job, width).unwrap();
        assert!(
            line.contains("fix") && line.ends_with("Check spaces"),
            "{line}"
        );
        assert!(composer::cells(&line) <= width);
    }
    job["feedback"][ALERT]["state"] = json!("superseded");
    job["feedback"]["owner"]["state"] = json!("verified received");
    assert!(warning(&job, 40).is_none());
    assert!(auto::label(&job).unwrap().ends_with("waiting for fix"));
    job["state"] = json!("Changes requested");
    assert!(auto::label(&job)
        .unwrap()
        .ends_with("waiting for fix · Changes requested"));
    job["feedback"]["owner"]["purpose"] = json!(Purpose::Planning);
    assert!(auto::label(&job)
        .unwrap()
        .ends_with("planning only · Changes requested"));
}

#[test]
fn narrow_warning_preserves_the_recovery_action() {
    let job = json!({"url":"https://github.com/example/repo/pull/96","feedback":{
        "owner":{"state":"pending","reason":"side chat","name":"handle-merge-conflicts-and-rebases"}
    }});
    let line = warning(&job, 76).unwrap();
    assert!(line.starts_with("#96 blocked · handle-"));
    assert!(line.ends_with("… · side chat · 0m00s · Return to main (⌃/)"));
    assert!(composer::cells(&line) <= 76);
    assert!(summary(&job)
        .next()
        .unwrap()
        .contains("handle-merge-conflicts-and-rebases"));
}

#[test]
fn blocked_rebase_never_routes_owner_instructions_to_lead() {
    let mut job = json!({"id":"review","feedback":{
        "owner":{"state":"pending","reason":"existing draft","since":now()-180.}
    }});
    assert!(due(&job, true));
    job["id"] = json!("rb-review");
    assert!(!due(&job, true));
}

#[test]
fn external_merge_archives_fix_attempt_but_tracks_new_planning_receipt() {
    let job = json!({"head":"a".repeat(40),"auto":{"round":1,"limit":6,"seen":["a".repeat(40)],
        "step":"MergedExternally","attempts":0,"poll":0,"until":1}});
    for (purpose, expected) in [(Purpose::AutoFix, false), (Purpose::Planning, true)] {
        let entry = json!({"purpose":purpose,"state":"checking"});
        assert_eq!(outstanding(&job, &entry), expected);
        assert!(outstanding(&V::Null, &entry));
    }
}

#[test]
fn uncertain_alert_covers_superseding_reports_until_resolution() {
    let mut p = json!({"reviews":{}});
    let job = json!({"state":"Changes requested","owners":["owner"],"url":"repo/pull/96",
        "feedback":{"owner":{"state":"superseded"}}});
    for key in ["first", "second"] {
        p["reviews"][key] = job.clone();
        p["reviews"][key]["id"] = json!(key);
    }
    p["reviews"]["first"]["feedback"][ALERT] = json!({"state":"superseded"});
    assert!(work(&p));
    assert!(needs_alert(&p, &p["reviews"]["first"]));
    assert!(!needs_alert(&p, &p["reviews"]["second"]));
    p["reviews"]["first"]["feedback"][ALERT] = json!({"state":"receipt unavailable"});
    incidents::acknowledge(&mut p, "first", "owner");
    assert!(!work(&p));
    incidents::acknowledge(&mut p, "second", "owner");
    p["reviews"]["third"] = job;
    p["reviews"]["third"]["id"] = json!("third");
    assert!(needs_alert(&p, &p["reviews"]["third"]));
}

#[test]
fn reopen_restores_findings_without_replaying_an_uncertain_alert() {
    let url = "https://github.com/example/repo/pull/96";
    let mut p = json!({"reviews":{}});
    for id in ["one", "two"] {
        p["reviews"][id] = json!({"id":id,"url":url,"state":"Changes requested","head":"abc",
            "owners":["owner"],"feedback":{"owner":{"state":"superseded"}}});
    }
    p["reviews"]["one"]["feedback"][ALERT] =
        json!({"state":"receipt unavailable","delivery_id":"original"});
    let request = json!({"url":url,"head":"abc"});
    incidents::observe(&mut p, url, incidents::Lifecycle::Closed);
    assert!(incidents::banner(&p, None, 100).is_none());
    assert!(!work(&p));
    incidents::observe(&mut p, url, incidents::Lifecycle::Open);
    assert!(incidents::banner(&p, None, 100).is_some());
    assert!(incidents::check(&p, &request).is_err());
    assert!(!work(&p));
    assert_eq!(
        p["reviews"]["one"]["feedback"][ALERT]["delivery_id"],
        "original"
    );
    incidents::observe(&mut p, url, incidents::Lifecycle::Merged);
    incidents::observe(&mut p, url, incidents::Lifecycle::Open);
    assert!(incidents::banner(&p, None, 100).is_none());
    assert!(!work(&p));
}

#[test]
fn alert_coverage_follows_the_pr_across_closure() {
    use incidents::Lifecycle;
    let url = "https://github.com/example/repo/pull/96";
    for receipt in ["verified received", "receipt unavailable", "draft_possible"] {
        let report = json!({"url":url,"state":"Changes requested","owners":["owner"],
            "feedback":{"owner":{"state":"superseded"}}});
        let mut p = json!({"reviews":{"anchor":report,"sibling":report}});
        for key in ["anchor", "sibling"] {
            p["reviews"][key]["id"] = json!(key);
        }
        let alert = json!({"state":receipt,"delivery_id":"original"});
        p["reviews"]["anchor"]["feedback"][ALERT] = alert.clone();
        incidents::acknowledge(&mut p, "anchor", "owner");
        assert!(!work(&p));
        for _ in 0..2 {
            incidents::observe(&mut p, url, Lifecycle::Closed);
            assert!(!work(&p));
            p = serde_json::from_str(&p.to_string()).unwrap();
            incidents::observe(&mut p, url, Lifecycle::Open);
            assert!(incidents::missed(&p["reviews"]["sibling"]));
            assert!(!work(&p), "{receipt}");
            assert_eq!(p["reviews"]["anchor"]["feedback"][ALERT], alert);
        }
        incidents::acknowledge(&mut p, "sibling", "owner");
        p["reviews"]["later"] = report;
        p["reviews"]["later"]["id"] = json!("later");
        incidents::observe(&mut p, url, Lifecycle::Closed);
        incidents::observe(&mut p, url, Lifecycle::Open);
        assert!(needs_alert(&p, &p["reviews"]["later"]));
    }
}

#[test]
fn ci_delivery_is_scoped_to_revision_owner_and_possible_submission() {
    let j = json!({"id":"new","url":"pr","head":"h","base_oid":"b","gate":Gate::CiFailed,
        "merge":true, "state":ReviewOutcome::MergeBlocked});
    let mut p = json!({"reviews":{"old":j}});
    let old = &mut p["reviews"]["old"];
    old["id"] = json!("old");
    for (state, sent) in [
        ("pending", false),
        ("superseded", false),
        ("checking", true),
        ("unknown", true),
        ("draft_possible", true),
        ("verified received", true),
    ] {
        p["reviews"]["old"]["feedback"]["owner"]["state"] = json!(state);
        assert_eq!(requested(&p, &j, "owner"), sent);
        assert!(!requested(&p, &j, "other"));
        let mut conflict = j.clone();
        conflict["gate"] = json!(Gate::Rebase);
        assert!(!requested(&p, &conflict, "owner"));
        conflict["owners"] = json!(["owner"]);
        assert!(rebase::allowed(&p, &conflict));
        let mut combined = p.clone();
        combined["reviews"]["old"]["gate"] = json!(Gate::Rebase);
        assert!(!requested(&combined, &conflict, "owner"));
        combined["reviews"]["old"]["auto"] = json!({});
        assert_eq!(requested(&combined, &j, "owner"), sent);
        assert_eq!(requested(&combined, &conflict, "owner"), sent);
        assert_eq!(rebase::allowed(&combined, &conflict), !sent);
        combined["reviews"]["old"]["feedback"]["owner"]["purpose"] = json!(Purpose::Planning);
        assert!(!requested(&combined, &conflict, "owner"));
        assert!(!requested(&combined, &j, "owner"));
        let standalone = json!({"rebases":p["reviews"]});
        assert_eq!(requested(&standalone, &conflict, "owner"), sent);
        assert!(!requested(&standalone, &j, "owner"));
    }
    for field in ["url", "head", "base_oid"] {
        let mut changed = j.clone();
        changed[field] = json!("different");
        assert!(!requested(&p, &changed, "owner"));
    }
}

#[test]
fn assertion_diagnosis_never_replaces_an_auto_fix() {
    let new = json!({"id":"new","url":"pr","head":"h","base_oid":"b","gate":Gate::Assertion});
    let mut old = new.clone();
    old["id"] = json!("old");
    for (mode, purpose, suppress) in [
        (V::Null, V::Null, false),
        (V::Null, json!(Purpose::Notice), false),
        (json!({}), json!(Purpose::Notice), false),
        (json!({}), json!(Purpose::Planning), false),
        (json!({}), V::Null, true),
        (json!({}), json!(Purpose::AutoFix), true),
    ] {
        old["auto"] = mode;
        for state in ["pending", "checking", "unknown", "verified received"] {
            old["feedback"]["owner"] = json!({"purpose":purpose,"state":state});
            let p = json!({"reviews":{"old":old}});
            assert_eq!(requested(&p, &new, "owner"), suppress && state != "pending");
            assert!(!requested(&p, &new, "other"));
            for field in ["url", "head", "base_oid"] {
                let mut moved = new.clone();
                moved[field] = json!("changed");
                assert!(!requested(&p, &moved, "owner"));
            }
        }
    }
}
