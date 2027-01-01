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
    Ok(Series::deserialize(&job["auto"])?)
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
    if remote(job)
        || job["merge"] != true
        || !(1..=12).contains(&s.limit)
        || !(1..=s.limit).contains(&s.round)
        || s.seen.last().map(String::as_str) != job["head"].as_str()
        || !matches!(s.step, Step::Running)
    {
        return Err("Invalid auto-merge grant".into());
    }
    implementer(p, job)?;
    Ok(())
}

pub(super) fn cancellable(job: &V) -> bool {
    matches!(
        read(job).map(|s| s.step),
        Ok(Step::Fix | Step::Check(_) | Step::Gates(_))
    )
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
    Delivered,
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
        FixReceipt::Delivered
    } else {
        FixReceipt::Uncertain
    }
}

pub(super) fn label(job: &V) -> Option<String> {
    let s = read(job).ok()?;
    let action = match s.step {
        Step::Running => job["phase"]
            .as_str()
            .filter(|_| phase(job) == Some(ReviewPhase::Reviewing))
            .unwrap_or(string(&job["state"]))
            .to_string(),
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
            } else if e["state"] == "verified received" {
                "waiting for fix"
            } else {
                e["reason"].as_str().unwrap_or(string(&e["state"]))
            };
            format!("{} · {status}", string(&e["name"]))
        }
        Step::Check(_) => "Verifying fix on GitHub".into(),
        Step::Gates(reason) => format!("Waiting · {reason}"),
        Step::Reconcile => "Checking merge on GitHub".into(),
        Step::Next(id) => format!("Continued in {id}"),
        Step::Stopped(reason) => format!("Stopped · {reason}"),
        Step::Cancelled => "Cancelled".into(),
        Step::MergedExternally => "Merged externally".into(),
        Step::Merged => "Merged".into(),
    };
    let action = s.blocker.unwrap_or(action);
    Some(format!("Auto {}/{} · {action}", s.round, s.limit))
}

fn retire(job: &mut V, s: &mut Series) {
    s.blocker = None;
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

pub(super) fn finished(p: &mut V, key: &str, state: ReviewOutcome) -> App<()> {
    use ReviewOutcome::*;
    let job = &mut p["reviews"][key];
    if job["auto"].is_null() {
        return Ok(());
    }
    let mut s = read(job)?;
    s.poll = 0.;
    s.attempts = 0;
    let reason = string(&job["failure_reason"]);
    s.step = match state {
        Merged => Step::Merged,
        Cancelled => Step::Cancelled,
        VerifyMerge => Step::Reconcile,
        ChangesRequested => Step::Fix,
        // An inconclusive assessment or local plan failure needs diagnosis.
        SupervisorFailed => Step::Stopped(verdict_line(job)),
        // The final preflight still has a review available, but no room
        // for a new revision. Wait for a rerun without requesting a push.
        PreflightBlocked if reason == "CI failed" && s.round == s.limit => {
            Step::Gates(reason.into())
        }
        PreflightBlocked | MergeBlocked if reason == "CI failed" => Step::Fix,
        PreflightBlocked | MergeBlocked
            if matches!(reason, "CI pending" | "CI error" | "Mergeability unknown") =>
        {
            Step::Gates(reason.into())
        }
        Failed
            if matches!(
                reason,
                "GitHub unavailable" | "PR base changed" | "Worker stopped or expired"
            ) =>
        {
            Step::Gates(reason.into())
        }
        TestsFailed | PreflightBlocked | MergeBlocked | Unverified | Failed | Passed => {
            Step::Stopped(verdict_line(job))
        }
    };
    // Keep the original deadline across preflight retries on this head.
    if review_started(job) {
        s.until = now() + 3600.;
    }
    if s.round >= s.limit
        && (matches!(s.step, Step::Fix) || matches!(s.step, Step::Gates(_)) && review_started(job))
    {
        s.step = Step::Stopped("round limit reached".into())
    }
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
    let panes = routing::snapshot(field(p, "sid")?)?;
    let pane = routing::main_pane(t, list(&panes)).ok_or("Unverified implementing pane")?;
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
    Ok(t)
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
    let retry = job["head"] == head && discussion::reconsider(job);
    let mut s = read(job)?;
    if !matches!(s.step, Step::Fix)
        || !github::oid(head)
        || (!retry && s.seen.iter().any(|h| h == head))
        || now() >= s.until
        || fix_receipt(p, job) != FixReceipt::Delivered
    {
        return Err("Expected a delivered fix request and a new full commit SHA".into());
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
            || fix_receipt(current, live) != FixReceipt::Delivered
            || implementer(current, live)? != t
            || current["sid"] != p["sid"]
        {
            return Err("Review or owner changed. Check the report.".into());
        }
        s.step = Step::Check(head.into());
        s.blocker = None;
        s.failures = 0;
        s.poll = 0.;
        s.attempts = 0;
        current["reviews"][key]["auto"] = json!(s);
        Ok(())
    })?;
    daemon::start(p, true)
}

pub fn tick(p: &V) -> App<()> {
    for job in jobs(p).filter(|j| waiting(j)) {
        let s = read(job)?;
        if now() < s.poll && now() < s.until {
            continue;
        }
        let key = field(job, "id")?;
        let pr = github::observe_url(field(job, "url")?).ok();
        db::edit(|data| {
            let current = db::current(data, field(p, "id")?)?;
            if current["reviews"][key] != *job {
                return Ok(());
            }
            advance(current, key, s, pr)?;
            let changed = &current["reviews"][key];
            if changed["auto"]["step"] != job["auto"]["step"] {
                db::record(current, &format!("Review {}", describe(changed)))?;
            }
            Ok(())
        })?;
    }
    Ok(())
}

fn advance(p: &mut V, key: &str, mut s: Series, pr: Option<V>) -> App<()> {
    let job = &p["reviews"][key];
    let reconcile = matches!(s.step, Step::Reconcile);
    if !reconcile && pr.as_ref().is_some_and(|pr| pr["state"] == "MERGED") {
        // No worker submitted a merge. Keep the original verdict and
        // suppress any unsent fix request without claiming a merge receipt.
        s.step = Step::MergedExternally;
        if fixing(job)
            && implementer(p, job).is_ok()
            && feedback::eligible(p, key, owner(job)?.0).is_some()
            && !backlog::reminders(p, job, owner(job)?.0).is_empty()
        {
            // Keep the original owner and receipt. The daemon may deliver
            // only the backlog pointer after this transition.
            s.blocker = None;
            p["reviews"][key]["auto"] = json!(s);
        } else {
            retire(&mut p["reviews"][key], &mut s);
        }
        return Ok(());
    }
    let problem = if now() >= s.until {
        Some("Timed out waiting for delivery, fix or checks")
    } else if !reconcile && implementer(p, job).is_err() {
        Some("Implementing agent changed")
    } else if fixing(job)
        && fix_receipt(p, job) == FixReceipt::Restart
        && matches!(
            string(&job["feedback"][owner(job)?.0]["state"]),
            "verified received" | "superseded"
        )
    {
        Some("Fix request superseded. Restart auto review with fresh confirmation.")
    } else if fixing(job)
        && matches!(
            string(&job["feedback"][owner(job)?.0]["state"]),
            "receipt unavailable" | "draft_possible"
        )
    {
        Some("Check feedback delivery")
    } else {
        None
    };
    if let Some(reason) = problem {
        stop(&mut p["reviews"][key], &mut s, reason);
        return Ok(());
    }
    s.attempts = s.attempts.saturating_add(1);
    s.poll = now() + f64::from(3u32 << s.attempts.min(5));
    let job = &mut p["reviews"][key];
    let Some(pr) = pr else {
        s.failures += 1;
        s.blocker = Some("GitHub unavailable · retrying".into());
        if s.failures >= 7 {
            stop(job, &mut s, "GitHub unavailable. Verify PR status")
        } else {
            job["auto"] = json!(s)
        }
        return Ok(());
    };
    s.failures = 0;
    s.blocker = None;
    if reconcile
        && pr["state"] == "MERGED"
        && pr["headRefOid"] == job["head"]
        && pr["baseRefName"] == job["base"]
        && github::oid(string(&pr["mergeCommit"]["oid"]))
    {
        job["commit"] = pr["mergeCommit"]["oid"].clone();
        job["state"] = json!("Merged");
        job["merge_outcome"] = json!("Merged");
        s.step = Step::Merged;
        retire(job, &mut s);
        feedback::enqueue(p, key);
        return Ok(());
    }
    if reconcile {
        if s.attempts >= 4 {
            stop(job, &mut s, "Uncertain merge. Check GitHub before retrying")
        } else {
            job["auto"] = json!(s)
        }
        return Ok(());
    }
    if pr["state"] != "OPEN" || pr["baseRefName"] != job["base"] {
        stop(job, &mut s, "PR closed, merged elsewhere or retargeted");
        return Ok(());
    }
    // A passing rerun can clear a CI gate, never a reviewer finding.
    // A missing rollup is insufficient even though ordinary M allows it.
    let ci_only = matches!(
        outcome(job),
        Some(ReviewOutcome::PreflightBlocked | ReviewOutcome::MergeBlocked)
    ) && job["failure_reason"] == "CI failed";
    let head = match &s.step {
        Step::Fix | Step::Gates(_) if ci_only && pr["headRefOid"] == job["head"] => {
            if pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] != "SUCCESS" {
                job["auto"] = json!(s);
                return Ok(());
            }
            field(job, "head")?
        }
        Step::Fix => {
            job["auto"] = json!(s);
            return Ok(());
        }
        Step::Check(head) => head.as_str(),
        Step::Gates(_) => field(job, "head")?,
        Step::Running
        | Step::Next(_)
        | Step::Stopped(_)
        | Step::Cancelled
        | Step::MergedExternally
        | Step::Merged
        | Step::Reconcile => return Err("Unexpected auto-merge step".into()),
    };
    if pr["headRefOid"] != head {
        stop(job, &mut s, "Unexpected head change");
        return Ok(());
    }
    if matches!(s.step, Step::Check(_))
        && head == job["head"]
        && (!discussion::reconsider(job) || pr["baseRefOid"] != job["base_oid"])
    {
        stop(job, &mut s, "Discussion revision changed");
        return Ok(());
    }
    if let Err(e) = github::preflight(&pr) {
        let mut gate = json!({});
        github::record_gate_failure(&mut gate, e);
        let reason = field(&gate, "failure_reason")?;
        match reason {
            "CI pending" | "CI error" | "Mergeability unknown" => {
                s.blocker = Some(format!("Waiting · {reason}"));
                job["auto"] = json!(s);
                return Ok(());
            }
            "CI failed" => (), // Bind the failure to the new SHA in a normal preflight.
            _ => {
                stop(job, &mut s, reason);
                return Ok(());
            }
        }
    }
    if head != job["head"] {
        s.seen.push(head.into());
    }
    // Only same-head retries before the fork keep their round.
    if review_started(job) || head != job["head"] {
        s.round += 1;
        s.until = now() + 3600.;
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
        "recipients",
        "url",
        "base",
        "merge",
        "required",
    ] {
        if let Some(value) = job.get(name) {
            next[name] = value.clone();
        }
    }
    let head = head.to_owned();
    let id = uid();
    s.step = Step::Running;
    s.attempts = 0;
    s.poll = 0.;
    extend(
        &mut next,
        json!({"auto":s,"id":id,"head":head,"base_oid":pr["baseRefOid"],"expires":s.until,"state":"Queued"}),
    );
    timing::start(&mut next, Stage::Queue);
    if Settings::saved(&next)? != Settings::default() {
        next["state"] = json!("Queued with settings");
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
