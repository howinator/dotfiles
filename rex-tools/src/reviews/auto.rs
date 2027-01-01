//! The last job in a series owns its continuation. All transitions compare
//! against the registry under lock. No review evidence crosses rounds.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Series {
    round: u8,
    limit: u8,
    seen: Vec<String>,
    step: Step,
    until: f64,
    poll: f64,
    attempts: u8,
    #[serde(default)]
    failures: u8,
    #[serde(default)]
    blocker: Option<String>,
    #[serde(default)]
    started: f64,
    #[serde(default)]
    retries: u8,
    #[serde(default)]
    timeouts: u8,
    #[serde(default)]
    ended: Option<f64>,
}

#[derive(Serialize, Deserialize)]
enum Step {
    Running,
    Fix,
    Check(String),
    Gates(String),
    Reconcile,
    Next(String),
    Stopped(String),
    Cancelled,
    MergedExternally,
    Merged,
}

fn read(job: &V) -> App<Series> {
    let mut s = Series::deserialize(&job["auto"])?;
    if s.started == 0. {
        s.started = s.until - 3600.;
    }
    if !(1..=12).contains(&s.limit)
        || !(1..=s.limit).contains(&s.round)
        || s.seen.last().map(String::as_str) != job["head"].as_str()
        || s.seen.len() > usize::from(s.round)
        || s.seen.iter().any(|h| !github::oid(h))
        || s.seen
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            != s.seen.len()
    {
        return Err("Invalid auto-merge grant".into());
    }
    Ok(s)
}

pub(super) fn init(job: &mut V) -> App<u8> {
    let limit = std::env::var("REX_AUTO_MERGE_ROUNDS")
        .unwrap_or_else(|_| "6".into())
        .parse::<u8>()
        .ok()
        .filter(|n| (1..=12).contains(n))
        .ok_or("Set REX_AUTO_MERGE_ROUNDS to 1 through 12")?;
    let TaskId(id) = owner(job)?;
    if !agents::uuid(string(&job["recipients"][id])) {
        return Err("Assign the implementing task’s main agent before auto-merge".into());
    }
    job["auto"] = json!(Series {
        round: 1,
        limit,
        seen: vec![field(job, "head")?.into()],
        step: Step::Running,
        until: now() + 3600.,
        poll: 0.,
        attempts: 0,
        failures: 0,
        started: now(),
        retries: 0,
        timeouts: 0,
        ended: None,
        blocker: None
    });
    Ok(limit)
}

fn owner(job: &V) -> App<TaskId<'_>> {
    let [id] = list(&job["owners"]) else {
        return Err("Auto-merge requires exactly one implementing task".into());
    };
    Ok(TaskId(db::key(id)?))
}

fn implementer<'a>(p: &'a V, job: &V) -> App<&'a V> {
    verified_owner(p, job, owner(job)?)
}

fn verified_owner<'a>(p: &'a V, job: &V, TaskId(id): TaskId<'_>) -> App<&'a V> {
    let t = db::task(p, id)?;
    let thread = field(&job["recipients"], id)?;
    if t["id"] != id
        || yes(&t["lead"])
        || yes(&t["finished"])
        || yes(&t["detached"])
        || !agents::uuid(thread)
        || t["main_agent"]["thread"] != thread
        || job["agent"]["thread"] == thread
        || job["thread"] == thread
    {
        return Err("Implementing agent changed or unavailable".into());
    }
    Ok(t)
}

pub(super) fn running(job: &V) -> bool {
    job["auto"].is_null() || read(job).is_ok_and(|s| matches!(s.step, Step::Running))
}

pub(super) fn validate(p: &V, job: &V) -> App<()> {
    if job["auto"].is_null() {
        return Ok(());
    }
    let s = read(job)?;
    if yes(&job["thread"])
        && jobs(p).any(|other| other["id"] != job["id"] && other["thread"] == job["thread"])
    {
        return Err("Review requires a fresh independent fork".into());
    }
    if now() >= s.until || remote(job) || job["merge"] != true || !matches!(s.step, Step::Running) {
        return Err("Invalid auto-merge grant".into());
    }
    implementer(p, job)?;
    Ok(())
}

pub(super) fn assignment_valid(p: &V, job: &V) -> bool {
    implementer(p, job).is_ok() && verify_assignment(p, job).is_ok()
}
pub(super) fn deliverable(p: &V, job: &V) -> bool {
    fixing(job)
        && read(job).is_ok_and(|s| now() < s.until && s.round < s.limit)
        && assignment_valid(p, job)
}
fn waiting_grant(job: &V) -> Option<Series> {
    read(job)
        .ok()
        .filter(|s| matches!(s.step, Step::Fix | Step::Check(_) | Step::Gates(_)))
}

pub(super) fn cancellable(job: &V) -> bool {
    waiting_grant(job).is_some()
}

pub fn waiting(job: &V) -> bool {
    matches!(
        read(job).map(|s| s.step),
        Ok(Step::Fix | Step::Check(_) | Step::Gates(_) | Step::Reconcile)
    )
}
pub(super) fn externally_merged(job: &V) -> bool {
    matches!(read(job).map(|s| s.step), Ok(Step::MergedExternally))
}

pub(super) fn fixing(job: &V) -> bool {
    matches!(read(job).map(|s| s.step), Ok(Step::Fix))
}
#[derive(PartialEq)]
pub(super) enum FixReceipt {
    Pending,
    Uncertain,
    Informed,
    Restart,
}

// A planning pointer can use the old owner queue after supersession. Only
// the original auto-fix request can satisfy the continuation prerequisite.
pub(super) fn fix_receipt(p: &V, job: &V) -> FixReceipt {
    use feedback::Purpose;
    let Ok(id) = owner(job) else {
        return FixReceipt::Restart;
    };
    let entry = &job["feedback"][id.0];
    if !yes(&entry["thread"]) || entry["thread"] != job["recipients"][id.0] {
        return FixReceipt::Restart;
    }
    let replaced = || feedback::replacement(p, job).is_some();
    match incidents::decision(entry) {
        Some(incidents::Decision::Dismissed) => return FixReceipt::Restart,
        Some(incidents::Decision::Acknowledged) if !replaced() && job["escalated"] != true => {
            return FixReceipt::Informed;
        }
        Some(incidents::Decision::Acknowledged) | None => (),
    }
    if entry["state"] == "pending" {
        return if replaced() {
            FixReceipt::Restart
        } else {
            FixReceipt::Pending
        };
    }
    if entry["state"] == "superseded" || job["escalated"] == true {
        return FixReceipt::Restart;
    }
    if entry["purpose"].is_null() {
        // Legacy mixed receipts cannot distinguish a superseded planning
        // pointer from a real fix prompt. Never infer authority from them.
        if yes(&entry["planning"]) && replaced() {
            return FixReceipt::Restart;
        }
    } else {
        match Purpose::deserialize(&entry["purpose"]) {
            Ok(Purpose::AutoFix) => (),
            Ok(Purpose::Planning | Purpose::Notice) | Err(_) => return FixReceipt::Restart,
        }
    }
    if entry["state"] == "verified received" {
        FixReceipt::Informed
    } else {
        FixReceipt::Uncertain
    }
}

fn worker_waiting_ci(job: &V) -> bool {
    job["timer"]["stage"] == "ciwait"
        && matches!(
            phase(job),
            Some(ReviewPhase::Reviewing | ReviewPhase::Verifying)
        )
}

pub(crate) fn next_action(project: &V, job: &V) -> Option<String> {
    let s = read(job).ok()?;
    let id = string(&job["id"]);
    Some(match s.step {
        Step::Fix => {
            let entry = &job["feedback"][owner(job).ok()?.0];
            let name = string(&entry["name"]);
            match fix_receipt(project,job) {
                FixReceipt::Restart => "Lead · Restart with fresh confirmation after this round stops".into(),
                FixReceipt::Uncertain => "Lead · Verify the original delivery before any further action".into(),
                FixReceipt::Pending => feedback::warning(job, 100).unwrap_or_else(|| format!("Daemon · Deliver one fix request to {name}")),
                FixReceipt::Informed if feedback::replacement(project,job).is_some() => "Owner · Superseded findings. Check the report before signaling an existing push".into(),
                FixReceipt::Informed if discussion::reconsider(job) => format!(
                    "Owner · Request fresh review with rex-project review-ready {id} {}",
                    string(&job["head"])
                ),
                FixReceipt::Informed => format!(
                    "{name} · Fix, test, push and run rex-project review-ready {id} FULL_SHA"
                ),
            }
        }
        Step::Check(head) => format!(
            "Daemon · Verify pushed head {} and checks",
            head.chars().take(12).collect::<String>()
        ),
        Step::Running if worker_waiting_ci(job) => {
            "Worker · Recheck trusted CI and the current test merge".into()
        }
        Step::Gates(_) => "Daemon · Recheck GitHub before starting a fresh attempt".into(),
        Step::Reconcile => "Lead · Verify merge on GitHub. Do not resubmit.".into(),
        Step::Stopped(_) => match serde_json::from_value(job["stop_gate"].clone())
            .unwrap_or_else(|_| Gate::read(job))
        {
            Gate::Approval => "Lead · Obtain required reviews and confirm again".into(),
            Gate::Protection => "Lead · Check branch protection and required checks".into(),
            Gate::CiFailed
            | Gate::Rebase
            | Gate::Unknown
            | Gate::Offline
            | Gate::Pending
            | Gate::Error
            | Gate::BaseMoved
            | Gate::Interrupted
            | Gate::Blocked
            | Gate::Assertion
            | Gate::Timeout => format!("Lead · Inspect rex-project reviews {id}"),
        },
        Step::Running | Step::Next(_) | Step::Cancelled | Step::MergedExternally | Step::Merged => {
            return None
        }
    })
}
pub(crate) fn visible(job: &V) -> bool {
    waiting(job)
        || read(job).is_ok_and(|s| {
            matches!(s.step, Step::Stopped(_))
                || matches!(s.step, Step::Running) && worker_waiting_ci(job)
        })
}

fn informed(entry: &V) -> bool {
    entry["state"] == "verified received"
        || matches!(
            incidents::decision(entry),
            Some(incidents::Decision::Acknowledged)
        )
}

pub(super) fn label(job: &V) -> Option<String> {
    let s = read(job).ok()?;
    let action = match &s.step {
        Step::Running if yes(&job["waiting"]) => verdict_line(job),
        Step::Running => job["phase"]
            .as_str()
            .filter(|_| phase(job) == Some(ReviewPhase::Reviewing))
            .unwrap_or(string(&job["state"]))
            .to_string(),
        Step::Fix if discussion::reconsider(job) => {
            "Owner · Request fresh review on this commit".into()
        }
        Step::Fix => {
            if let Some(line) = feedback::owner_blocker(job, usize::MAX) {
                return Some(format!("Auto {}/{} · {line}", s.round, s.limit));
            }
            let e = &job["feedback"][owner(job).ok()?.0];
            let status = if matches!(
                feedback::Purpose::deserialize(&e["purpose"]),
                Ok(feedback::Purpose::Planning)
            ) {
                "planning only"
            } else if informed(e) {
                "waiting for fix"
            } else {
                e["reason"].as_str().unwrap_or(string(&e["state"]))
            };
            let verdict = verdict_line(job);
            let reason = job["failure_reason"].as_str().unwrap_or(&verdict);
            [string(&e["name"]), status, reason]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" · ")
        }
        Step::Check(_) => "Verifying fix on GitHub".into(),
        Step::Gates(reason) => reason.clone(),
        Step::Reconcile => "Checking merge on GitHub".into(),
        Step::Next(id) => format!("Continued in {id}"),
        Step::Stopped(reason) => reason.clone(),
        Step::Cancelled => "Cancelled".into(),
        Step::MergedExternally => "Merged externally".into(),
        Step::Merged => "Merged".into(),
    };
    let elapsed = (s.ended.unwrap_or_else(now) - s.started).max(0.) as u64;
    let action = match &s.step {
        Step::Stopped(_) => format!("Stopped {elapsed}s · Lead check report · {action}"),
        Step::Gates(_) | Step::Check(_) | Step::Fix | Step::Reconcile => {
            let reason = s.blocker.unwrap_or(action);
            let who =
                if matches!(s.step, Step::Fix) && informed(&job["feedback"][owner(job).ok()?.0]) {
                    if Gate::read(job) == Gate::Rebase {
                        "Owner rebase"
                    } else {
                        "Owner fix"
                    }
                } else if matches!(s.step, Step::Reconcile) {
                    "Daemon verify only"
                } else if matches!(s.step, Step::Fix) {
                    "Daemon check delivery"
                } else {
                    "Daemon retry"
                };
            format!(
                "Waiting {elapsed}s · {who} · {}",
                reason.trim_start_matches("Waiting · ")
            )
        }
        Step::Running if worker_waiting_ci(job) => {
            format!("Waiting {elapsed}s · Worker rechecking trusted CI")
        }
        Step::Running if yes(&job["waiting"]) => format!("Waiting {elapsed}s · {action}"),
        Step::Running | Step::Next(_) | Step::Cancelled | Step::MergedExternally | Step::Merged => {
            action
        }
    };
    Some(format!("Auto {}/{} · {action}", s.round, s.limit))
}

fn retire(job: &mut V, s: &mut Series) {
    s.blocker = None;
    s.ended = Some(now());
    job["auto"] = json!(s);
    if job["feedback"].is_object() {
        let Ok(id) = owner(job).map(|id| id.0.to_owned()) else {
            return;
        };
        let entry = &mut job["feedback"][&id];
        if entry["state"] == "pending" {
            entry["state"] = json!("superseded");
            remove(entry, "reason");
        }
    }
}
pub(super) fn cancel(job: &mut V) -> App<()> {
    let mut s = read(job)?;
    s.step = Step::Cancelled;
    retire(job, &mut s);
    Ok(())
}
fn stop(job: &mut V, s: &mut Series, reason: &str) {
    s.step = Step::Stopped(reason.into());
    retire(job, s);
    feedback::intervene(job);
}

// The worker enters Reviewing before GitHub preflight. Auto-merge always
// records the independent reviewer session once it has been identified.
fn review_started(job: &V) -> bool {
    yes(&job["thread"])
}

#[derive(Debug, PartialEq)]
enum Continuation {
    Done,
    Cancel,
    Verify,
    Fix,
    Wait,
    Stop,
}
fn continuation(state: ReviewOutcome, gate: Gate, last: bool, bound: bool) -> Continuation {
    use Continuation::*;
    use ReviewOutcome::*;
    match state {
        Merged => Done,
        Cancelled => Cancel,
        VerifyMerge => Verify,
        ChangesRequested => Fix,
        SupervisorFailed if gate == Gate::Assertion => Fix,
        SupervisorFailed if gate == Gate::Timeout => Wait,
        PreflightBlocked | MergeBlocked if gate == Gate::Rebase => Fix,
        PreflightBlocked if gate == Gate::CiFailed && last => Wait,
        PreflightBlocked | MergeBlocked if gate == Gate::CiFailed => Fix,
        PreflightBlocked | MergeBlocked if gate.waiting() => Wait,
        Failed if !bound && matches!(gate, Gate::Offline | Gate::BaseMoved | Gate::Interrupted) => {
            Wait
        }
        TestsFailed | SupervisorFailed | PreflightBlocked | MergeBlocked | Unverified | Failed
        | Passed => Stop,
    }
}

pub(super) fn finished(p: &mut V, key: &str, state: ReviewOutcome) -> App<()> {
    let job = &mut p["reviews"][key];
    if job["auto"].is_null() {
        return Ok(());
    }
    // An invalid saved grant must not roll back recovery of sibling jobs.
    // Preserve it for diagnosis without allowing a continuation or owner fix.
    if !running(job)
        && matches!(
            state,
            ReviewOutcome::Failed | ReviewOutcome::Cancelled | ReviewOutcome::VerifyMerge
        )
    {
        job["invalid_auto"] = job["auto"].take();
        feedback::intervene(job);
        return Ok(());
    }
    let mut s = read(job)?;
    if !matches!(s.step, Step::Running) {
        return Err("Attempt already settled".into());
    }
    s.poll = 0.;
    s.attempts = 0;
    let gate = Gate::read(job);
    s.step = match continuation(
        state,
        gate,
        s.round == s.limit,
        yes(&job["waiting"]) && !yes(&job["resolution"]),
    ) {
        Continuation::Done => Step::Merged,
        Continuation::Cancel => Step::Cancelled,
        Continuation::Verify => Step::Reconcile,
        Continuation::Fix => Step::Fix,
        Continuation::Wait => Step::Gates(string(&job["failure_reason"]).into()),
        Continuation::Stop => Step::Stopped(verdict_line(job)),
    };
    if matches!(s.step, Step::Gates(_)) {
        if gate == Gate::Timeout {
            s.timeouts = s.timeouts.saturating_add(1);
            s.step = if s.timeouts > 1 {
                Step::Stopped("Repeated supervisor timeout".into())
            } else {
                Step::Gates("Supervisor timeout".into())
            };
        }
        s.retries = s.retries.saturating_add(1);
        if s.retries > 6 {
            s.step = Step::Stopped(format!("Repeated blocker · {}", verdict_line(job)));
        } else if s.retries > 1 || matches!(gate, Gate::Timeout | Gate::Interrupted) {
            s.poll = now() + f64::from(3u32 << s.retries.min(5));
        }
    }
    if now() >= s.until && matches!(s.step, Step::Fix | Step::Gates(_)) {
        s.step = Step::Stopped("Timed out".into());
    }
    if s.round >= s.limit
        && (matches!(s.step, Step::Fix) || matches!(s.step, Step::Gates(_)) && review_started(job))
    {
        s.step = Step::Stopped("round limit reached".into())
    }
    if matches!(s.step, Step::Stopped(_)) {
        s.ended = Some(now());
    }
    job["observe_after"] = json!(now());
    job["auto"] = json!(s);
    match s.step {
        Step::Fix | Step::Merged => feedback::enqueue(p, key),
        Step::Stopped(_) => feedback::intervene(job),
        Step::Gates(_) | Step::Reconcile | Step::Cancelled => (),
        Step::Running | Step::Next(_) | Step::Check(_) | Step::MergedExternally => unreachable!(),
    }
    Ok(())
}

pub(super) fn sender<'a>(p: &'a V, here: &V, job: &V) -> App<&'a V> {
    let t = if job["auto"].is_null() {
        let task = db::by_window(p, field(here, "window_id")?);
        if !list(&job["owners"]).contains(&task["id"]) {
            return Err("Not a review owner".into());
        }
        verified_owner(p, job, TaskId(db::key(&task["id"])?))?
    } else {
        implementer(p, job)?
    };
    verify_command(p, here, t)?;
    Ok(t)
}

pub(super) fn verify_command(p: &V, here: &V, t: &V) -> App<()> {
    let panes = routing::snapshot(field(p, "sid")?)?;
    let pane = routing::main_pane(t, list(&panes)).ok_or("Unverified main pane")?;
    // Signals come from a command, not from terminal input. With multiple
    // writers require both the invoking thread and the live main title.
    if yes(&pane["side_chat"]) {
        let mut bound = pane.clone();
        routing::input_candidates(std::iter::once(&mut bound))?;
        if bound["thread"] != pane["thread"]
            || bound["path"] != pane["path"]
            || std::env::var("CODEX_THREAD_ID").as_deref() != Ok(field(pane, "thread")?)
        {
            return Err("Signal from the original implementing pane".into());
        }
    }
    if pane["id"] != here["block_id"]
        || t["window"] != here["window_id"]
        || pane["thread"] != t["main_agent"]["thread"]
    {
        return Err("Signal from the original implementing pane".into());
    }
    Ok(())
}

pub(super) fn escalate(job: &mut V) -> App<()> {
    if fixing(job) {
        let mut s = read(job)?;
        stop(job, &mut s, "Finding needs a lead decision");
    } else if job["feedback"]["@lead"].is_null() {
        feedback::intervene(job);
    }
    Ok(())
}

pub fn signal(p: &V, here: &V, key: &str, head: &str) -> App<()> {
    let job = &p["reviews"][key];
    let t = sender(p, here, job)?;
    let retry = job["head"] == head && !yes(&job["resolution"]) && discussion::reconsider(job);
    let mut s = read(job)?;
    if !matches!(s.step, Step::Fix)
        || !github::oid(head)
        || s.round >= s.limit
        || (!retry && (head == merge_target(job)["head"] || s.seen.iter().any(|h| h == head)))
        || now() >= s.until
        || incidents::closed(job)
        || fix_receipt(p, job) != FixReceipt::Informed
        || !assignment_valid(p, job)
    {
        return Err(
            "Expected a delivered or acknowledged fix request and a new full commit SHA".into(),
        );
    }
    let pr = github::target(field(job, "url")?)?;
    if pr["headRefOid"] != head
        || pr["baseRefName"] != job["base"]
        || (retry && pr["baseRefOid"] != job["base_oid"])
    {
        return Err("Pushed head or base branch does not match GitHub".into());
    }
    let pid = field(p, "id")?;
    db::edit(|data| {
        let current = db::current(data, pid)?;
        let live = &current["reviews"][key];
        // A concurrent poll can advance its timers while gh is running.
        // Require the entire grant, assignment and delivery to stay pinned.
        let mut expected = job.clone();
        for field in ["poll", "attempts", "failures", "blocker"] {
            if let Some(value) = live["auto"].get(field) {
                expected["auto"][field] = value.clone();
            }
        }
        if live != &expected
            || live["id"] != key
            || live["project"] != pid
            || now() >= s.until
            || fix_receipt(current, live) != FixReceipt::Informed
            || !assignment_valid(current, live)
            || implementer(current, live)? != t
            || current["sid"] != p["sid"]
        {
            return Err("Review or owner changed. Check the report.".into());
        }
        incidents::acknowledge(current, key, field(t, "id")?);
        s.step = Step::Check(head.into());
        s.blocker = None;
        s.failures = 0;
        s.poll = 0.;
        s.attempts = 0;
        current["reviews"][key]["observe_after"] = json!(now());
        current["reviews"][key]["auto"] = json!(s);
        Ok(())
    })?;
    daemon::start(p, true)
}

// Manual refresh and polling terminate the same waiting grants. A possible
// merge submission still needs the worker's exact commit reconciliation.
pub(super) fn observe_lifecycle(p: &mut V, key: &str, state: incidents::Lifecycle) -> bool {
    use incidents::Lifecycle;
    let job = &p["reviews"][key];
    let Some(mut s) = waiting_grant(job) else {
        return false;
    };
    match state {
        Lifecycle::Open => return false,
        Lifecycle::Closed => stop(&mut p["reviews"][key], &mut s, "PR closed"),
        Lifecycle::Merged => {
            s.step = Step::MergedExternally;
            // Only the optional planning pointer may survive an external merge.
            if fixing(job)
                && implementer(p, job).is_ok()
                && owner(job).is_ok_and(|id| {
                    feedback::eligible(p, key, id.0).is_some()
                        && !backlog::reminders(p, job, id.0).is_empty()
                })
            {
                s.blocker = None;
                p["reviews"][key]["auto"] = json!(s);
            } else {
                retire(&mut p["reviews"][key], &mut s);
            }
        }
    }
    true
}

pub(super) fn settle(p: &mut V, key: &str, evidence: &V) -> App<()> {
    let j = &mut p["reviews"][key];
    if j["auto"].is_null() || !yes(&evidence["state"]) {
        return Ok(());
    }
    let mut s = read(j)?;
    if !matches!(s.step, Step::Reconcile) {
        return Ok(());
    }
    match settlement(j, evidence) {
        None | Some(Settlement::ReleaseHold) => (),
        Some(Settlement::Confirmed(commit)) => {
            j["commit"] = json!(commit);
            j["state"] = json!(ReviewOutcome::Merged);
            j["merge_outcome"] = json!("Merged");
            j["scan_merge"] = json!(true);
            s.step = Step::Merged;
            retire(j, &mut s);
            feedback::enqueue(p, key);
        }
        Some(Settlement::External) => {
            s.step = Step::MergedExternally;
            retire(j, &mut s);
        }
        Some(Settlement::Unconfirmed) => stop(
            j,
            &mut s,
            "Submission not confirmed. Check GitHub before fresh confirmation",
        ),
    }
    Ok(())
}

pub(super) fn due(job: &V) -> bool {
    waiting(job) && read(job).is_ok_and(|s| now() >= s.poll || now() >= s.until)
}
pub(super) fn tick(p: &V, prs: &[V]) -> App<()> {
    for job in jobs(p).filter(|j| due(j)) {
        let s = read(job)?;
        let key = field(job, "id")?;
        let pr = lifecycle::find(prs, job).cloned();
        db::edit_observed(|data, guard| {
            let current = db::current(data, field(p, "id")?)?;
            let unchanged = current["reviews"][key] == *job && current["sid"] == p["sid"];
            if let Some((order, state)) = pr.as_ref().and_then(|pr| {
                Some((
                    graphql::LookupOrder::deserialize(&pr["lookupOrder"]).ok()?,
                    incidents::Lifecycle::deserialize(&pr["state"]).ok()?,
                ))
            }) {
                incidents::observe_snapshot(current, p, field(job, "url")?, order, state);
            }
            if !unchanged || !waiting(&current["reviews"][key]) {
                return Ok(());
            }
            if !lifecycle::still_current(guard, job, pr.as_ref())? {
                return Ok(());
            }
            if matches!(s.step, Step::Reconcile) && submission_resolved(current, job) {
                let evidence = current["merge_checks"][key].clone();
                settle(current, key, &evidence)?;
            } else {
                advance(current, key, s, pr)?;
            }
            let changed = &current["reviews"][key];
            if changed["auto"]["step"] != job["auto"]["step"] {
                db::record(current, &format!("Review {}", describe(changed)))?;
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Observation<'a> {
    Unavailable,
    Merged,
    Closed,
    Open {
        head: &'a str,
        base_oid: &'a str,
        success: bool,
        requested: bool,
        gate: Option<(Gate, &'static str)>,
    },
}

enum Decision<'a> {
    Wait(Option<String>),
    External,
    Halt(&'static str),
    Human(Gate, &'static str),
    Queue {
        head: &'a str,
        base_oid: &'a str,
        spend: bool,
    },
}

fn observation<'a>(job: &V, pr: Option<&'a V>) -> App<Observation<'a>> {
    let Some(pr) = pr else {
        return Ok(Observation::Unavailable);
    };
    if pr["state"] == "MERGED" {
        return Ok(Observation::Merged);
    }
    if pr["state"] != "OPEN" || pr["baseRefName"] != job["base"] {
        return Ok(Observation::Closed);
    }
    let requested = if fixing(job) {
        let entry = &job["feedback"][owner(job)?.0];
        entry["state"] != "pending" || informed(entry)
    } else {
        false
    };
    let gate = if github::missing_required_ci(job, pr) {
        Some((Gate::Unknown, "CI unavailable"))
    } else {
        match github::preflight(pr) {
            // Trusted preflight defers Actions verification to the worker.
            // A red rollup alone cannot prove recovery or authorize a fix.
            Ok(())
                if requested
                    && Gate::read(job) == Gate::Rebase
                    && github::ci(pr) == Some("FAILURE") =>
            {
                Some((Gate::Pending, "CI red · awaiting owner fix or rerun"))
            }
            Ok(()) => None,
            Err(e) => {
                let Some(failure) = e.downcast_ref::<CheckFailure>() else {
                    return Err(e);
                };
                Some((failure.gate, failure.reason))
            }
        }
    };
    Ok(Observation::Open {
        head: field(pr, "headRefOid")?,
        base_oid: field(pr, "baseRefOid")?,
        requested,
        success: github::ci(pr) == Some("SUCCESS"),
        gate,
    })
}

// No registry edits, network requests, reads of display labels or ID allocation.
impl Series {
    fn decide<'a>(
        &self,
        observation: Observation<'a>,
        reviewed: bool,
        target: &str,
        original_gate: Option<Gate>,
        reconsider_base: Option<&str>,
        invalid: Option<&'static str>,
    ) -> App<Decision<'a>> {
        use Decision::*;
        let reconcile = matches!(self.step, Step::Reconcile);
        if !reconcile && matches!(observation, Observation::Merged) {
            return Ok(External);
        }
        if let Some(reason) = invalid {
            return Ok(Halt(reason));
        }
        let (head, base_oid, success, gate, requested) = match observation {
            Observation::Unavailable if self.failures >= 6 => {
                return Ok(Halt("GitHub unavailable. Verify PR status"))
            }
            Observation::Unavailable => {
                return Ok(Wait(Some("GitHub unavailable · retrying".into())))
            }
            Observation::Open {
                head,
                base_oid,
                success,
                gate,
                requested,
            } if !reconcile => (head, base_oid, success, gate, requested),
            Observation::Closed if !reconcile => {
                return Ok(Halt("PR closed, merged elsewhere or retargeted"))
            }
            Observation::Closed | Observation::Merged | Observation::Open { .. } => {
                return Ok(Wait(None))
            }
        };
        // Rebase guidance includes CI fixes. CI guidance alone never
        // authorizes a rebase, even after a verified delivery.
        let changed_fix = matches!(
            (original_gate, gate),
            (Some(Gate::Rebase), Some((Gate::CiFailed, _)))
                | (Some(Gate::CiFailed), Some((Gate::Rebase, _)))
        );
        match &self.step {
            Step::Fix if head == target && changed_fix => {
                if requested && original_gate == Some(Gate::Rebase) {
                    return Ok(Wait(gate.map(|(_, reason)| {
                        format!("{reason} · awaiting original owner fix")
                    })));
                }
            }
            Step::Fix | Step::Gates(_)
                if original_gate == Some(Gate::CiFailed) && head == target =>
            {
                if !success {
                    return Ok(Wait(None));
                }
            }
            Step::Fix
                if head == target
                    && original_gate == Some(Gate::Rebase)
                    && !matches!(gate, Some((Gate::Rebase, _))) => {}
            Step::Fix => return Ok(Wait(None)),
            Step::Check(expected) if expected == head && head == target => {
                if reconsider_base != Some(base_oid) {
                    return Ok(Halt("Discussion revision changed"));
                }
            }
            Step::Check(expected) if expected == head && !self.seen.iter().any(|h| h == head) => (),
            Step::Gates(_) if head == target => (),
            Step::Check(_) | Step::Gates(_) => return Ok(Halt("Unexpected head change")),
            Step::Running
            | Step::Next(_)
            | Step::Stopped(_)
            | Step::Cancelled
            | Step::MergedExternally
            | Step::Merged
            | Step::Reconcile => return Err("Unexpected auto-merge step".into()),
        }
        if let Some((gate, reason)) = gate {
            if gate.waiting() {
                return Ok(Wait(Some(format!("Waiting · {reason}"))));
            }
            if !matches!(gate, Gate::CiFailed | Gate::Rebase) {
                return Ok(Human(gate, reason));
            }
        }
        let spend = reviewed || self.seen.last().map(String::as_str) != Some(head);
        if spend && self.round >= self.limit {
            return Ok(Halt("round limit reached"));
        }
        Ok(Queue {
            head,
            base_oid,
            spend,
        })
    }
}

fn advance(p: &mut V, key: &str, mut s: Series, pr: Option<V>) -> App<()> {
    let job = &p["reviews"][key];
    let event = observation(job, pr.as_ref())?;
    let invalid = if now() >= s.until {
        Some("Timed out waiting for delivery, fix or checks")
    } else if !matches!(s.step, Step::Reconcile) && !assignment_valid(p, job) {
        Some("Implementing agent or leadership changed")
    } else if fixing(job)
        && fix_receipt(p, job) == FixReceipt::Restart
        && matches!(
            string(&job["feedback"][owner(job)?.0]["state"]),
            "verified received" | "superseded"
        )
    {
        Some("Fix request superseded. Restart auto review with fresh confirmation.")
    } else if fixing(job)
        && fix_receipt(p, job) != FixReceipt::Informed
        && feedback::receipt(&job["feedback"][owner(job)?.0]) == feedback::Receipt::Unusable
    {
        Some("Check feedback delivery")
    } else if fixing(job)
        && fix_receipt(p, job) != FixReceipt::Informed
        && now() - job["observe_after"].as_f64().unwrap_or(s.started) > 600.
        && feedback::receipt(&job["feedback"][owner(job)?.0]) != feedback::Receipt::Received
    {
        Some("Feedback stalled. Inspect receipt before contacting owner")
    } else {
        None
    };
    let original_gate = matches!(
        outcome(job),
        Some(ReviewOutcome::PreflightBlocked | ReviewOutcome::MergeBlocked)
    )
    .then(|| Gate::read(job));
    let decision = s.decide(
        event,
        review_started(job),
        field(merge_target(job), "head")?,
        original_gate,
        if discussion::reconsider(job) && !yes(&job["resolution"]) {
            job["base_oid"].as_str()
        } else {
            None
        },
        invalid,
    )?;
    // The new attempt inherits this wait’s slot. dispatch_plan limits concurrent workers.
    let plan_only = matches!(decision, Decision::External)
        && fixing(job)
        && implementer(p, job).is_ok()
        && feedback::eligible(p, key, owner(job)?.0).is_some()
        && !backlog::reminders(p, job, owner(job)?.0).is_empty();
    let job = &mut p["reviews"][key];
    let (head, base_oid, spend) = match decision {
        Decision::External => {
            s.step = Step::MergedExternally;
            if plan_only {
                s.blocker = None;
                job["auto"] = json!(s);
            } else {
                retire(job, &mut s);
            }
            return Ok(());
        }
        Decision::Human(gate, reason) => {
            job["stop_gate"] = json!(gate);
            stop(job, &mut s, reason);
            return Ok(());
        }
        Decision::Halt(reason) => {
            stop(job, &mut s, reason);
            return Ok(());
        }
        Decision::Wait(blocker) => {
            s.failures = if matches!(event, Observation::Unavailable) {
                s.failures.saturating_add(1)
            } else {
                0
            };
            s.blocker = blocker;
            s.attempts = s.attempts.saturating_add(1);
            s.poll = now() + f64::from(3u32 << s.attempts.min(5));
            job["auto"] = json!(s);
            return Ok(());
        }
        Decision::Queue {
            head,
            base_oid,
            spend,
        } => (head, base_oid, spend),
    };
    let pr = pr.as_ref().ok_or("Missing branch evidence")?;
    s.blocker = None;
    s.failures = 0;
    if head != job["head"] {
        s.seen.push(head.into());
        s.retries = 0;
        s.timeouts = 0;
    }
    if spend {
        s.round += 1;
    }
    let mut next = json!({});
    for name in [
        "route",
        "settings",
        "project",
        "sid",
        "lead",
        "role",
        "agent",
        "window",
        "pid",
        "owners",
        "owner_names",
        "recipients",
        "url",
        "base",
        "merge",
        "required",
        "require_ci",
    ] {
        if let Some(value) = job.get(name) {
            next[name] = value.clone();
        }
    }
    if github::ci(pr).is_some() {
        next["require_ci"] = json!(true);
    }
    if !yes(&job["waiting"])
        && yes(&job["resolve_once"])
        && github::clean_start(pr, &job["resolve_once"]["branch"])
    {
        next["resolve_once"] = job["resolve_once"].clone();
    }
    let head = head.to_owned();
    let id = uid();
    s.step = Step::Running;
    s.attempts = 0;
    s.poll = 0.;
    extend(
        &mut next,
        json!({"auto":s,"id":id,"head":head,"base_oid":base_oid,"expires":s.until,"state":"Queued"}),
    );
    timing::start(&mut next, Stage::Queue);
    if Settings::saved(&next)? != Settings::default() {
        next["state"] = json!("Queued with settings");
    }
    if let Err(reason) = incidents::check(p, &next) {
        stop(&mut p["reviews"][key], &mut s, &reason.to_string());
        return Ok(());
    }
    if verify_lead(p, &next).is_err() || !p["reviews"][&id].is_null() {
        stop(
            &mut p["reviews"][key],
            &mut s,
            "Grant expired or leadership changed",
        );
        return Ok(());
    }
    let old = &mut p["reviews"][key];
    let mut prior = read(old)?;
    // Transfer the series reservation to the queue in this locked edit.
    // lifecycle::dispatch_plan also bounds claims from older registries.
    prior.step = Step::Next(id.clone());
    retire(old, &mut prior);
    old["reported"] = json!(true);
    p["reviews"][&id] = next;
    Ok(())
}

#[test]
fn migrated_waits_and_budget() {
    let head = "a".repeat(40);
    let mut j = json!({"head":head,"failure_reason":"CI failed","state":"Merge blocked",
        "auto":{"round":1,"limit":2,"attempts":0,"poll":0,"until":100,"step":"Fix","seen":[head]}});
    let open = |success| Observation::Open {
        head: &head,
        base_oid: "base",
        success,
        requested: true,
        gate: None,
    };
    let mut s = read(&j).unwrap();
    for (success, ci_only, queues) in [
        (true, false, false),
        (false, true, false),
        (true, true, true),
    ] {
        assert_eq!(
            matches!(
                s.decide(
                    open(success),
                    true,
                    &head,
                    ci_only.then_some(Gate::CiFailed),
                    None,
                    None
                )
                .unwrap(),
                Decision::Queue { spend: true, .. }
            ),
            queues
        );
    }
    s.step = Step::Check(head.clone());
    for (base, allowed) in [(None, false), (Some("old"), false), (Some("base"), true)] {
        let decision = s.decide(open(true), true, &head, None, base, None).unwrap();
        assert_eq!(
            matches!(decision, Decision::Queue { spend: true, .. }),
            allowed
        );
    }
    s.round = 2;
    assert!(matches!(
        s.decide(open(true), true, &head, None, Some("base"), None)
            .unwrap(),
        Decision::Halt("round limit reached")
    ));
    s.step = Step::Fix;
    assert!(matches!(
        s.decide(open(true), true, &head, Some(Gate::CiFailed), None, None)
            .unwrap(),
        Decision::Halt(_)
    ));
    for step in [
        json!("Cancelled"),
        json!({"Stopped":"limit"}),
        json!({"Next":"other"}),
        json!("Merged"),
    ] {
        j["auto"]["step"] = step;
        assert!(read(&j)
            .unwrap()
            .decide(open(true), true, &head, Some(Gate::CiFailed), None, None)
            .is_err());
    }
    assert_eq!(
        continuation(ReviewOutcome::MergeBlocked, Gate::CiFailed, false, true),
        Continuation::Fix
    );
    assert_eq!(
        continuation(ReviewOutcome::Failed, Gate::BaseMoved, false, true),
        Continuation::Stop
    );
    assert_eq!(
        continuation(ReviewOutcome::Failed, Gate::Interrupted, false, false),
        Continuation::Wait
    );
}

#[test]
fn observed_gates_never_override_a_required_owner_signal() {
    let head = "a".repeat(40);
    let mut series = read(&json!({"head":head, "auto":{"round":1,"limit":3,
        "seen":[head],"until":100,"attempts":0,"poll":0,"step":"Fix"}}))
    .unwrap();
    for gate in [
        Gate::Rebase,
        Gate::CiFailed,
        Gate::Pending,
        Gate::Approval,
        Gate::Protection,
    ] {
        let pr = Observation::Open {
            head: &head,
            base_oid: "base",
            success: gate != Gate::CiFailed,
            requested: true,
            gate: Some((gate, "gate")),
        };
        series.step = Step::Fix;
        assert!(matches!(
            series.decide(pr, true, &head, None, None, None).unwrap(),
            Decision::Wait(_)
        ));
        series.step = Step::Gates("pending".into());
        let decision = series.decide(pr, true, &head, None, None, None).unwrap();
        assert!(matches!(
            (gate, decision),
            (
                Gate::Rebase | Gate::CiFailed,
                Decision::Queue { spend: true, .. }
            ) | (Gate::Pending, Decision::Wait(_))
                | (Gate::Approval | Gate::Protection, Decision::Human(..))
        ));
    }
    series.step = Step::Fix;
    for (old, new) in [
        (Gate::CiFailed, Gate::Rebase),
        (Gate::Rebase, Gate::CiFailed),
    ] {
        for requested in [false, true] {
            let pr = Observation::Open {
                head: &head,
                base_oid: "base",
                requested,
                success: false,
                gate: Some((new, "changed")),
            };
            let decision = series
                .decide(pr, false, &head, Some(old), None, None)
                .unwrap();
            assert!(matches!(
                (requested && old == Gate::Rebase, decision),
                (true, Decision::Wait(Some(_))) | (false, Decision::Queue { spend: false, .. })
            ));
        }
    }
    for failures in 0..=6 {
        series.failures = failures;
        let d = series
            .decide(Observation::Unavailable, false, &head, None, None, None)
            .unwrap();
        assert_eq!(matches!(d, Decision::Halt(_)), failures == 6);
    }
}
