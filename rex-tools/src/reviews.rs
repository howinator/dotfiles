//! Persisted, supervised Overview reviews. A review is bound to the original
//! independent lead, pane, PID, conversation, PR head, base and one supervisor.
mod machine;
use machine::{Effect, Event, Gate};
pub mod auto;
pub mod backlog;
pub mod chat;
mod ci;
mod coverage;
pub mod discussion;
pub(crate) mod feedback;
mod fork;
pub(crate) use fork::preserves_commits;
pub(crate) mod github;
pub mod history;
pub mod incidents;
pub(crate) mod lifecycle;
pub(crate) mod record;
pub mod stack;
pub(crate) mod timing;
use super::*;
use registry as db;
use repo_settings::{Provider, Settings};
use std::process::{Command, Stdio};
use support::*;
use timing::Stage;

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Route {
    Local,
    Remote,
}

pub fn remote(job: &V) -> bool {
    job["route"] == "remote"
}
pub fn reviewer<'a>(p: &'a V, url: &str) -> Option<&'a V> {
    jobs(p)
        .rev()
        .find(|job| !remote(job) && string(&job["url"]).eq_ignore_ascii_case(url))
}
// A review can be started from a Git hook or an unusual shell environment.
// Scope Git to the disposable directory for both the worker and reviewer chat.
pub(crate) fn checkout_git(root: &std::path::Path) -> Command {
    let mut cmd = Command::new("git");
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_TEMPLATE_DIR",
    ] {
        cmd.env_remove(key);
    }
    cmd.current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["-c", "core.hooksPath=/dev/null"]);
    cmd
}

#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
enum ReviewPhase {
    Queued,
    // An older daemon may still be finishing work during an upgrade.
    // It only claims "Queued" and must never run configured jobs as Codex.
    #[serde(rename = "Queued with settings")]
    Configured,
    #[serde(rename = "Queued remote merge")]
    Remote,
    Starting,
    Reviewing,
    WaitingForOwner,
    WaitingForChecks,
    ReadyToVerify,
    Verifying,
    Merging,
}
fn phase(job: &V) -> Option<ReviewPhase> {
    serde_json::from_value(job["state"].clone()).ok()
}
pub fn queued(job: &V) -> bool {
    match phase(job) {
        Some(ReviewPhase::Queued | ReviewPhase::Configured | ReviewPhase::Remote) => true,
        Some(
            ReviewPhase::WaitingForOwner
            | ReviewPhase::WaitingForChecks
            | ReviewPhase::ReadyToVerify
            | ReviewPhase::Verifying
            | ReviewPhase::Starting
            | ReviewPhase::Reviewing
            | ReviewPhase::Merging,
        )
        | None => false,
    }
}
pub fn active(job: &V) -> bool {
    phase(job).is_some()
}
pub fn merge_label(job: &V) -> &str {
    use ReviewPhase::*;
    if job["merge"] != true {
        return "Not requested";
    }
    match phase(job) {
        Some(Queued | Remote | Configured | Starting | Reviewing) => "Authorized",
        Some(WaitingForOwner) => "Waiting for owner",
        Some(WaitingForChecks) => "Waiting for CI",
        Some(ReadyToVerify) => "Ready to verify",
        Some(Verifying) => "Verifying",
        Some(Merging) => "Submitting",
        None => job["merge_outcome"].as_str().unwrap_or("Not confirmed"),
    }
}

pub fn cancellable(job: &V) -> bool {
    if auto::cancellable(job) {
        return true;
    }
    match phase(job) {
        Some(
            ReviewPhase::Queued
            | ReviewPhase::Remote
            | ReviewPhase::Configured
            | ReviewPhase::Starting
            | ReviewPhase::Reviewing
            | ReviewPhase::WaitingForOwner
            | ReviewPhase::WaitingForChecks
            | ReviewPhase::ReadyToVerify
            | ReviewPhase::Verifying,
        ) => true,
        Some(ReviewPhase::Merging) | None => false,
    }
}
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
enum ReviewOutcome {
    #[serde(rename = "Changes requested")]
    ChangesRequested,
    #[serde(rename = "Unverified checks")]
    Unverified,
    #[serde(rename = "Tests incomplete or failed")]
    TestsFailed,
    #[serde(rename = "Supervisor tests failed")]
    SupervisorFailed,
    #[serde(rename = "Preflight blocked")]
    PreflightBlocked,
    #[serde(rename = "Merge blocked")]
    MergeBlocked,
    #[serde(rename = "Passed")]
    Passed,
    #[serde(rename = "Merged")]
    Merged,
    #[serde(rename = "Cancelled")]
    Cancelled,
    #[serde(rename = "Verify merge")]
    VerifyMerge,
    #[serde(rename = "Failed")]
    Failed,
}
#[derive(PartialEq)]
enum Feedback {
    Fix,
    Diagnose,
    Inform,
    None,
}
impl ReviewOutcome {
    fn feedback(self) -> Feedback {
        match self {
            Self::ChangesRequested => Feedback::Fix,
            Self::TestsFailed | Self::SupervisorFailed | Self::MergeBlocked => Feedback::Diagnose,
            Self::PreflightBlocked => Feedback::None,
            Self::Passed | Self::Merged => Feedback::Inform,
            Self::Unverified | Self::Cancelled | Self::VerifyMerge | Self::Failed => Feedback::None,
        }
    }
}
fn outcome(job: &V) -> Option<ReviewOutcome> {
    serde_json::from_value(job["state"].clone()).ok()
}
pub fn notice_priority(job: &V) -> u8 {
    use ReviewOutcome::*;
    match outcome(job) {
        Some(VerifyMerge) => 0,
        Some(
            ChangesRequested | Unverified | TestsFailed | SupervisorFailed | PreflightBlocked
            | MergeBlocked | Failed,
        )
        | None => 1,
        Some(Passed | Merged | Cancelled) => {
            if yes(&job["error"]) {
                1
            } else {
                2
            }
        }
    }
}

pub fn notice_detail(job: &V) -> String {
    use ReviewOutcome::*;
    if job["conflict"] == true {
        let files = list(&job["files"])
            .iter()
            .map(string)
            .collect::<Vec<_>>()
            .join(", ");
        return terminal::clip(
            &format!("Owner · {} {files}", string(&job["owner_names"])),
            300,
        );
    }
    let verification = string(&job["verification"]);
    let detail = if yes(&job["error"]) {
        string(&job["error"])
    } else {
        match outcome(job) {
            // The supervisor stops on the first failure.
            Some(SupervisorFailed) => {
                let last = verification.lines().next_back().unwrap_or_default();
                last.strip_suffix(string(&job["supervisor_hint"]))
                    .unwrap_or(last)
            }
            Some(ChangesRequested) => string(job.get("blocking").unwrap_or(&job["findings"])),
            Some(TestsFailed) if yes(&job["verification_blocker"]) => {
                string(&job["verification_blocker"])
            }
            Some(TestsFailed) => string(&job["tests"]),
            Some(Unverified) if coverage::incomplete(job) => {
                string(&job["coverage"]["diagnostics"])
            }
            Some(Unverified) => verification,
            Some(
                PreflightBlocked | MergeBlocked | Failed | VerifyMerge | Cancelled | Merged
                | Passed,
            )
            | None => string(&job["summary"]),
        }
    };
    let detail = if detail.is_empty() {
        string(&job["summary"])
    } else {
        detail
    };
    let limit = if notice_priority(job) < 2 { 300 } else { 96 };
    if detail.chars().count() <= limit {
        return detail.to_owned();
    }
    // Keep the command and its trailing exit status or diagnostic.
    let tail = detail.char_indices().rev().nth(limit / 3 - 1).unwrap().0;
    format!(
        "{}…{}",
        detail.chars().take(2 * limit / 3 - 1).collect::<String>(),
        &detail[tail..]
    )
}

// Lua objects do not preserve insertion order. Project the typed settlement
// decision alongside each job ID in the same locked registry write.
pub fn index_badges(project: &mut V) {
    let Some(jobs) = project["reviews"].as_object() else {
        return;
    };
    let order: Vec<_> = jobs
        .iter()
        .map(|(id, job)| json!({"id":id,"resolved":submission_resolved(project, job)}))
        .collect();
    project["review_badges"] = V::Array(order);
}

pub(super) fn work_hint(pr: &V) -> Option<&'static str> {
    use ReviewPhase::*;
    Some(
        match serde_json::from_value::<ReviewPhase>(pr["rexPhase"].clone()).ok()? {
            Queued | Configured | Remote => "Review queued",
            Starting | Reviewing => "Agent reviewing",
            WaitingForOwner => "Waiting on owner",
            WaitingForChecks => "CI pending",
            ReadyToVerify | Verifying => "Verifying checks",
            Merging => "Merging",
        },
    )
}

// Active reviews and current revision filters need an explicit SHA.
fn verification_head(pr: &V) -> Option<&str> {
    pr["headRefOid"]
        .as_str()
        .filter(|head| !head.trim().is_empty())
}

// Reports retain the original verdict. Live labels use the same overlay as
// priority::pull, so a settled warning cannot contradict the current action.
pub fn live_label(job: &V, pr: &V) -> bool {
    if matches!(outcome(job), Some(ReviewOutcome::VerifyMerge)) {
        return yes(&pr["rexVerify"])
            && pr["rexVerifyId"] == job["id"]
            && pr["rexVerifyHead"] == job["head"];
    }
    if needs_fix(job) {
        return yes(&pr["rexChanges"]) && findings_head(pr).is_some_and(|sha| job["head"] == sha);
    }
    !active(job) || yes(&pr["rexReview"])
}

// Attempts are append-ordered. A cancellation or an inconclusive check
// cannot revoke findings or replace their delivery receipts.
// Preserve outstanding findings on the last known revision without treating
// it as the current head for active reviews or merge verification.
fn findings_head(pr: &V) -> Option<&str> {
    verification_head(pr).or_else(|| verification_head(&pr["rexPriorAlerts"]))
}

pub fn outstanding_fix<'a>(project: &'a V, pr: &V) -> Option<&'a V> {
    use ReviewOutcome::*;
    let url = pr["url"].as_str()?;
    let head = findings_head(pr)?;
    for job in jobs(project)
        .rev()
        .filter(|job| job["head"] == head && string(&job["url"]).eq_ignore_ascii_case(url))
    {
        match outcome(job) {
            Some(ChangesRequested) => return Some(job),
            Some(Passed | Merged) => return None,
            // A merge gate can fail after the code review has approved this head.
            Some(SupervisorFailed | MergeBlocked | VerifyMerge) => {
                if job["review_outcome"] == "Approved" {
                    return None;
                }
            }
            Some(PreflightBlocked | Unverified | TestsFailed | Cancelled | Failed) | None => {}
        }
    }
    None
}

fn ci_fix(job: &V) -> bool {
    job["merge"] == true
        && job["auto"].is_null()
        && !remote(job)
        && matches!(
            outcome(job),
            Some(ReviewOutcome::PreflightBlocked | ReviewOutcome::MergeBlocked)
        )
        && job.get("gate").is_some()
        && Gate::read(job) == Gate::CiFailed
}

fn owner_action(job: &V) -> Feedback {
    if auto::fixing(job) || ci_fix(job) {
        Feedback::Fix
    } else if !job["auto"].is_null() && outcome(job) != Some(ReviewOutcome::Merged) {
        Feedback::None
    } else {
        outcome(job).map_or(Feedback::None, ReviewOutcome::feedback)
    }
}
pub fn needs_fix(job: &V) -> bool {
    owner_action(job) == Feedback::Fix
}
pub fn jobs(p: &V) -> impl DoubleEndedIterator<Item = &V> {
    p["reviews"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
}
// Waiting series reserve capacity but leave the GitHub badge visible.
pub fn active_urls(project: &V) -> impl Iterator<Item = String> + '_ {
    jobs(project)
        .filter(|job| active(job))
        .filter_map(|job| job["url"].as_str())
        .map(str::to_ascii_lowercase)
}

pub fn latest<'a>(p: &'a V, url: &str) -> Option<&'a V> {
    jobs(p)
        .rev()
        .find(|job| string(&job["url"]).eq_ignore_ascii_case(url))
}

// A changed diff or a later review-only verdict says nothing about whether
// GitHub accepted a previous submission. Keep the original attempt visible.
pub fn uncertain_submission<'a>(p: &'a V, pr: &V) -> Option<&'a V> {
    if pr["state"] != "OPEN" {
        return None;
    }
    uncertain_for_url(p, pr["url"].as_str()?)
}

// Pending rebase deliveries have a URL but no PR snapshot. Apply the same
// history rule under the registry lock, including after a daemon restart.
pub(crate) fn uncertain_for_url<'a>(p: &'a V, url: &str) -> Option<&'a V> {
    jobs(p)
        .rev()
        .filter(|job| string(&job["url"]).eq_ignore_ascii_case(url))
        // A confirmed merge ends this PR's history. An observation settles
        // only its own attempt, so keep looking past settled submissions.
        .take_while(|job| !matches!(outcome(job), Some(ReviewOutcome::Merged)))
        .find(|job| {
            matches!(outcome(job), Some(ReviewOutcome::VerifyMerge)) && !submission_resolved(p, job)
        })
}

pub(crate) fn same_pr(a: &V, b: &V) -> bool {
    matches!((a["url"].as_str(), b["url"].as_str()), (Some(x), Some(y)) if !x.is_empty() && x.eq_ignore_ascii_case(y))
}

enum Settlement<'a> {
    Confirmed(&'a str),
    External,
    Unconfirmed,
    ReleaseHold,
}

// A missing receipt is not evidence of a different merge. Use the same
// classification for fresh observations and saved checks after restart.
fn settlement<'a>(job: &V, check: &'a V) -> Option<Settlement<'a>> {
    match string(&check["state"]) {
        "OPEN" | "CLOSED" => Some(Settlement::Unconfirmed),
        "MERGED" if job["auto"].is_null() => Some(Settlement::ReleaseHold),
        "MERGED" => {
            let head = check["head"].as_str()?;
            let base = check["base"].as_str()?;
            if !github::oid(head) || base.is_empty() {
                return None;
            }
            if head != merge_target(job)["head"] || base != job["base"] {
                return Some(Settlement::External);
            }
            let commit = check["commit"].as_str()?;
            github::oid(commit).then_some(Settlement::Confirmed(commit))
        }
        _ => None,
    }
}

pub fn submission_resolved(p: &V, job: &V) -> bool {
    let check = &p["merge_checks"][string(&job["id"])];
    matches!(outcome(job), Some(ReviewOutcome::VerifyMerge))
        && same_pr(check, job)
        && settlement(job, check).is_some()
        && check["githubObservedAt"].as_f64().is_some_and(|t| {
            t > job["activity_at"]
                .as_f64()
                .or_else(|| check["after"].as_f64())
                .unwrap_or(f64::INFINITY)
        })
}

// Keep the submitted attempt immutable. Persist evidence separately by
// attempt ID so a later submission on the same PR gets its own hold.
pub(crate) fn reconcile_submissions(p: &V, prs: &[V]) -> App<Option<V>> {
    let mut updates = json!({});
    for job in jobs(p).filter(|j| {
        matches!(outcome(j), Some(ReviewOutcome::VerifyMerge)) && !submission_resolved(p, j)
    }) {
        let id = field(job, "id")?;
        let prior = &p["merge_checks"][id];
        let Some(after) = job["activity_at"]
            .as_f64()
            .or_else(|| prior["after"].as_f64())
        else {
            // Legacy attempts have no trustworthy completion time.
            updates[id] = json!({"after":now()});
            continue;
        };
        let Some(pr) = prs.iter().find(|pr| same_pr(pr, job)) else {
            continue;
        };
        if yes(&pr["stale"])
            || yes(&pr["localAt"])
            || yes(&pr["incomplete"])
            || !pr["githubObservedAt"]
                .as_f64()
                .is_some_and(|t| t > after && t <= now())
            || !matches!(string(&pr["state"]), "OPEN" | "MERGED" | "CLOSED")
            || !github::oid(string(&pr["headRefOid"]))
            || !github::oid(string(&pr["baseRefOid"]))
            || !yes(&pr["baseRefName"])
        {
            continue;
        }
        let evidence = json!({"after":after,"state":pr["state"],"githubObservedAt":pr["githubObservedAt"],
            "head":pr["headRefOid"],"base_oid":pr["baseRefOid"],"base":pr["baseRefName"],"commit":pr["mergeCommit"]["oid"],"url":job["url"]});
        if settlement(job, &evidence).is_some() {
            updates[id] = evidence;
        }
    }
    if !yes(&updates) {
        return Ok(None);
    }
    db::edit_observed(|data, guard| {
        let current = db::current(data, field(p, "id")?)?;
        for (id, evidence) in updates.as_object().unwrap() {
            if current["reviews"][id] == p["reviews"][id]
                && current["merge_checks"][id] == p["merge_checks"][id]
            {
                if yes(&evidence["state"])
                    && !guard.current(
                        field(evidence, "url")?,
                        evidence["githubObservedAt"].as_f64().unwrap_or_default(),
                    )?
                {
                    continue;
                }
                current["merge_checks"][id] = evidence.clone();
                auto::settle(current, id, evidence)?;
            }
        }
        Ok(Some(current.clone()))
    })
}

// Follow the action on the rendered row. A later review can coexist
// with an unresolved submission or earlier findings on this revision.
// Cancellation and chat have their own targets.
pub fn report_job<'a>(project: &'a V, pr: &V) -> Option<&'a V> {
    let url = pr["url"].as_str()?;
    if yes(&pr["rexVerify"]) {
        let id = pr["rexVerifyId"].as_str()?;
        return project["reviews"]
            .get(id)
            .filter(|job| string(&job["url"]).eq_ignore_ascii_case(url) && live_label(job, pr));
    }
    if yes(&pr["rexChanges"])
        && !yes(&pr["rexFixing"])
        && priority::pull(pr, false).priority == priority::Priority::Changes
    {
        return outstanding_fix(project, pr);
    }
    latest(project, url)
}

// Keep compact, trusted labels separate from diagnostics and the worker state.
#[derive(Debug)]
struct CheckFailure {
    gate: Gate,
    reason: &'static str,
    detail: String,
}
impl std::fmt::Display for CheckFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}
impl std::error::Error for CheckFailure {}
fn failed(reason: &'static str, detail: impl ToString) -> Error {
    gate_error(Gate::Blocked, reason, detail)
}
fn gate_error(gate: Gate, reason: &'static str, detail: impl ToString) -> Error {
    Box::new(CheckFailure {
        gate,
        reason,
        detail: detail.to_string(),
    })
}

pub fn outcome_line(job: &V) -> String {
    auto::label(job).unwrap_or_else(|| verdict_line(job))
}
fn verdict_line(job: &V) -> String {
    if active(job) && yes(&job["waiting"]) {
        return if phase(job) == Some(ReviewPhase::Merging) {
            "Review passed · Merging".into()
        } else {
            string(&job["phase"]).into()
        };
    }
    if job["merge"] == true
        && (matches!(outcome(job), Some(ReviewOutcome::Failed))
            || matches!(outcome(job), Some(ReviewOutcome::MergeBlocked)) && yes(&job["conflict"]))
        && yes(&job["merge_block"])
    {
        let review = if job["approve"] == true && job["passed"] == true {
            "Review passed"
        } else {
            job["review_outcome"]
                .as_str()
                .unwrap_or("Review incomplete")
        };
        let changed = if yes(&job["revision_changed"]) {
            " · Revision changed · Review again"
        } else {
            ""
        };
        return format!("{review} · {}{changed}", string(&job["merge_block"]));
    }
    use ReviewOutcome::*;
    let state = string(&job["state"]);
    let verdict = job["review_outcome"].as_str().unwrap_or_else(|| {
        if job["approve"] == true && job["passed"] == true {
            "Approved"
        } else {
            "Review incomplete"
        }
    });
    match outcome(job) {
        Some(VerifyMerge) => format!("{verdict} · Verify merge on GitHub"),
        Some(Failed) => {
            let reason = job["failure_reason"].as_str().unwrap_or_else(|| {
                if job["error"] == "Original lead conversation unavailable." {
                    "Lead unverified"
                } else {
                    "See report"
                }
            });
            if job["merge"] == true && (yes(&job["review_outcome"]) || job["verified"] == true) {
                format!("{verdict} · Merge blocked · {reason}")
            } else {
                format!("Review failed · {reason}")
            }
        }
        Some(PreflightBlocked | MergeBlocked) => {
            let label = if matches!(outcome(job), Some(PreflightBlocked)) {
                "Review skipped".to_owned()
            } else {
                format!("{verdict} · Merge blocked")
            };
            match job["failure_reason"].as_str() {
                Some(reason) => format!("{label} · {reason}"),
                None => label,
            }
        }
        Some(SupervisorFailed) => {
            let hint = string(&job["supervisor_hint"]);
            format!("{verdict} · Supervisor blocked{hint}")
        }
        Some(TestsFailed) => "Verification blocked · Reviewer assessment".into(),
        Some(ChangesRequested | Unverified | Passed | Merged | Cancelled) | None => state.into(),
    }
}

pub fn describe(job: &V) -> String {
    let label = if remote(job) && phase(job) == Some(ReviewPhase::Reviewing) {
        "Checking GitHub approval and CI".into()
    } else if job["auto"].is_null() && phase(job) == Some(ReviewPhase::Reviewing) {
        string(job.get("phase").unwrap_or(&job["state"])).to_owned()
    } else {
        outcome_line(job)
    };
    let number = string(&job["url"]).rsplit('/').next().unwrap_or_default();
    let suffix = if incidents::missed(job) {
        " · Feedback blocked"
    } else if feedback::attention(job) {
        " · Check delivery"
    } else if feedback::lead_pending(job) {
        " · Lead notification pending"
    } else if feedback::pending(job) {
        " · Feedback pending"
    } else {
        ""
    };
    format!("#{number} · {} · {}{suffix}", label, string(&job["id"]))
}

fn report(project: &V, job: &V, include_history: bool) -> String {
    report_sections(project, job, include_history)
        .into_iter()
        .map(|(title, body)| {
            if title.is_empty() {
                body
            } else {
                format!("{title}\n{body}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn report_sections(project: &V, job: &V, include_history: bool) -> Vec<(&'static str, String)> {
    let mode = if remote(job) {
        "Remote merge · GitHub approval and CI · Local review skipped"
    } else if job["merge"] == true {
        "Review and merge"
    } else {
        "Review only"
    };
    let title = describe(job);
    let mut lines = vec![format!("{mode} · {}", history::revision(job))];
    if !job["auto"].is_null() && !active(job) {
        lines.push(format!("Round result · {}", verdict_line(job)));
    }
    if let Some(verdict) = job["review_outcome"].as_str() {
        lines.push(format!("Reviewer · {verdict}"));
    }
    if job["merge"] == true {
        lines.push(format!("Merge · {}", merge_label(job)));
    }
    if yes(&job["resolution"]) {
        lines.push(format!(
            "Attested head · {}",
            string(&merge_target(job)["head"])
        ));
    }
    if yes(&job["owner_names"]) {
        lines.push(format!("Owner · {}", string(&job["owner_names"])));
    }
    if yes(&job["files"]) {
        lines.push(format!(
            "Conflict files · {}",
            list(&job["files"])
                .iter()
                .map(string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if yes(&job["conflict"]) {
        lines.push(
            "Run rex-project rebase --request TASK. Review and confirm again after push.".into(),
        );
    }
    if let Some(id) = job["reused_review"].as_str() {
        lines.push(format!("Reused approval from review {id}"));
        if let Some(head) = job["reviewed_head"].as_str() {
            if job["trusted_resolution"] == true {
                lines.push("Trusted rebase resolution in upstream-edited files".into());
            }
            lines.push(format!(
                "Originally reviewed {head} against {}",
                string(&job["reviewed_base_oid"])
            ));
        }
    }
    if let (false, Ok(s)) = (remote(job), Settings::saved(job)) {
        lines.push(s.label());
        if s.graphite() {
            lines.push(format!("Graphite · trunk {} · Verify parent and restack before resubmission. Review changed revisions again.",s.trunk()));
        }
    }
    lines.extend(feedback::summary(job));
    if incidents::requests(job).next().is_some() {
        let id = string(&job["id"]);
        lines.push(format!(
            "Owner · rex-project ack-review {id} after reading · Lead · rex-project dismiss-review {id} · Neither approves merging."
        ));
    }
    if let Some(text) = job["feedback"].as_str().filter(|t| !t.is_empty()) {
        lines.push(format!("Feedback · {text}"));
    }
    if yes(&job["error"]) {
        lines.push(format!("Error · {}", string(&job["error"])));
    }
    if matches!(outcome(job), Some(ReviewOutcome::VerifyMerge)) {
        lines.push("Check GitHub before taking action. Do not retry the merge.".into());
    }
    if feedback::lead_notice(job) && job["state"] == "Merged" {
        lines.push("Lead action · Verify the merge and follow only authorized project steps. Preserve active previews. Only the lead may activate changes or reload Rex.".into());
    }
    let replaced = feedback::replacement(project, job).is_some();
    let receipt = auto::fixing(job).then(|| auto::fix_receipt(project, job));
    if let Some(action) = auto::next_action(project, job) {
        lines.push(action);
    }
    if job["escalated"] == true {
        lines.push(
            "Lead · Resolve the disputed finding or flagged risk before continuing. Check the evidence below."
                .into(),
        );
    } else if replaced {
        lines.push(
            "Superseded verdict · Ignore earlier fix requests. Do not push for these findings."
                .into(),
        );
        if receipt == Some(auto::FixReceipt::Informed) && !discussion::reconsider(job) {
            lines.push(format!("Auto round still open · If a new head is already pushed, run rex-project review-ready {} $(git rev-parse HEAD) from the original implementing pane. Do not create a commit just to continue. Do not merge.", string(&job["id"])));
        }
    } else if discussion::reconsider(job) {
        lines.push("Owner · Findings reconsidered. Request fresh review on this commit without a token change. Do not merge.".into());
    } else if matches!(
        receipt,
        Some(auto::FixReceipt::Informed | auto::FixReceipt::Pending)
    ) {
        if Gate::read(job) == Gate::Rebase || job["conflict"] == true {
            lines.push(format!("Owner · Verify the PR branch and current base. Fetch and rebase onto origin/{}. Preserve both sides, resolve conflicts, rerun tests and check CI. Include confirmed CI fixes in the same push. Push only with an explicit lease on {}. Stop and report unsafe resolutions.", string(&job["base"]),string(&merge_target(job)["head"])));
        }
        lines.push(format!("Owner action · Verify this revision is still current. Fix only confirmed PR defects, test and push to this same PR. Then run rex-project review-ready {} $(git rev-parse HEAD) from your main task pane. Report infrastructure or ambiguous failures to the lead instead. Do not merge.",string(&job["id"])));
    } else if job["auto"].is_null() && needs_fix(job) {
        lines.push("Owner action · Verify only confirmed blockers on this open head, fix, test and push to this PR. Report the new head and test results for fresh review. Do not merge.".into())
    }
    match receipt {
        Some(auto::FixReceipt::Restart) => lines.push("Fix request unavailable · A planning receipt cannot authorize continuation. Restart auto review with fresh confirmation after the old round stops.".into()),
        Some(auto::FixReceipt::Uncertain) => lines.push("Fix delivery unverified · Check the original receipt. Do not resend or signal.".into()),
        Some(auto::FixReceipt::Pending | auto::FixReceipt::Informed) | None => (),
    }
    if (matches!(
        receipt,
        Some(auto::FixReceipt::Informed | auto::FixReceipt::Pending)
    ) || job["auto"].is_null() && needs_fix(job))
        && job["escalated"] != true
        && !replaced
        && !discussion::reconsider(job)
    {
        lines.push("Before re-review · Use each active blocker’s rule and reported cases for regression tests. State the rule, reproduce each defect and trace its root cause through analogous paths and consumers. Fix the class, add table or sequence tests for neighboring cases, report coverage and uncertainty. Discuss disputed findings before editing.".into());
        if let Some(previous) = job["previous_blocked"].as_str() {
            lines.push(format!("Compare rex-project reviews {previous}. If both revisions failed on the same theme, reassess the design and plan coverage before another narrow fix."));
        }
    }
    let next = match outcome(job) {
        Some(ReviewOutcome::PreflightBlocked | ReviewOutcome::MergeBlocked) if remote(job) =>
            "Remote merge blocked. Check GitHub approval and CI. No local review or tests ran.",
        Some(ReviewOutcome::TestsFailed) => "Owner · Report evidence for the failed check on this revision. Lead · Investigate the review environment. No push requested.",
        Some(ReviewOutcome::SupervisorFailed) => "Lead · Check the supervisor environment and reproduce the failed command in a fresh checkout. Owner · Report any differences. No push requested.",
        Some(ReviewOutcome::MergeBlocked) if job["verified"] != true && !ci::owns(string(&job["url"])) => "Review passed. Supervisor checks did not run. Owner · Check the GitHub gate above and report status. No push requested.",
        Some(ReviewOutcome::MergeBlocked) => "Reviewer approved. Owner · Check the GitHub gate above and report status. No push requested.",
        Some(ReviewOutcome::PreflightBlocked) => "Review and tests did not run. Lead · Check the GitHub gate above or use v for review only.",
        Some(ReviewOutcome::ChangesRequested | ReviewOutcome::Passed | ReviewOutcome::Merged |
             ReviewOutcome::Cancelled | ReviewOutcome::VerifyMerge | ReviewOutcome::Failed |
             ReviewOutcome::Unverified) | None => "",
    };
    if lifecycle::watching_ci(job) {
        lines.push(
            "Daemon · Watching pending CI for failures only. No push requested. M has ended."
                .into(),
        );
    } else if ci_fix(job) {
        lines.push("Confirmed CI failure · Inspect the failed checks. After pushing, request a fresh review. M has ended.".into());
    } else if !job["auto"].is_null()
        && !auto::waiting(job)
        && matches!(outcome(job), Some(ReviewOutcome::SupervisorFailed))
    {
        lines.push(next.into());
    } else if !replaced && job["auto"].is_null() && !next.is_empty() {
        lines.push(next.into());
        lines.push(
            if remote(job) {
                "After resolution, press m to check again. No automatic retry."
            } else if job["merge"] == true {
                "After resolution, confirm M again for required checks. No automatic retry."
            } else {
                "After resolution, request a fresh review with v."
            }
            .into(),
        );
    }
    if coverage::incomplete(job) {
        lines.push("Lead · Check unverified evidence before acting. Only numbered blockers are confirmed. Request a fresh review for incomplete coverage.".into());
        if matches!(outcome(job), Some(ReviewOutcome::Unverified)) {
            lines.push("No push requested.".into());
        }
    } else if matches!(outcome(job), Some(ReviewOutcome::Unverified)) {
        if !job["auto"].is_null() {
            lines.push("Lead · Investigate incomplete command evidence. No push requested.".into());
        }
        lines.push("Request a fresh review under the current policy.".into());
    }
    let mut sections = vec![("", format!("{title}\n{}", lines.join("\n")))];
    let history = include_history.then(|| record::read(project, string(&job["url"]), false));
    if let Some(record) = &history {
        sections.push((
            "PR history",
            format!(
                "{}\nrex-project reviews --pr {} --full",
                record.summary,
                string(&job["url"])
            ),
        ));
    }
    sections.extend(history::sections(project, job, false));
    if let Some(lines) = backlog::carried(project, job) {
        sections.push(("Earlier backlog", lines));
    }
    for (heading, key) in [
        ("Summary", "summary"),
        ("Verification", "tests"),
        (
            if job["passed"] == false {
                "Reviewer evidence"
            } else {
                "Supervisor"
            },
            "verification",
        ),
    ] {
        if yes(&job[key]) {
            sections.push((heading, string(&job[key]).to_owned()))
        }
    }
    let mut lines = vec![format!(
        "{}\n{} → {} @ {}",
        string(&job["url"]),
        string(&job["head"]),
        string(&job["base"]),
        string(&job["base_oid"])
    )];
    if yes(&job["waiting"]) {
        lines.push(format!(
            "Owner rebase · {} · main @ {} · {}",
            string(&job["waiting"]),
            string(&job["advanced"]),
            list(&job["paths"])
                .iter()
                .map(string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
        if yes(&job["resolution"]) {
            lines.push(format!(
                "Owner confirmed · {} · supervisor target",
                string(&job["resolution"]["head"])
            ));
        }
    }
    if yes(&job["commands"]) {
        lines.push(format!(
            "Test commands · {}",
            list(&job["commands"])
                .iter()
                .map(string)
                .collect::<Vec<_>>()
                .join(" · ")
        ))
    }
    for key in ["thread", "commit"] {
        if let Some(text) = job[key].as_str().filter(|t| !t.is_empty()) {
            lines.push(format!(
                "{}{} · {text}",
                key[..1].to_ascii_uppercase(),
                &key[1..]
            ))
        }
    }
    lines.extend(timing::describe(job));
    lines.extend(feedback::lines(job));
    sections.push(("Details", lines.join("\n")));
    if let Some(record) = history.filter(|r| !r.detail.is_empty()) {
        sections.push(("Record details", record.detail))
    }
    sections
}

pub fn cli(pid: &str, key: Option<&str>) -> App<()> {
    let project = load(pid)?;
    if let Some(key) = key {
        let job = project["reviews"].get(key).ok_or("Unknown review")?;
        for line in incidents::related(&project, job) {
            println!("{}", terminal::clean(&line));
        }
        for line in report(&project, job, true).lines() {
            println!("{}", terminal::clean(line))
        }
    } else {
        for job in jobs(&project).rev() {
            println!(
                "{}",
                terminal::clean(&format!("{} {}", describe(job), string(&job["url"])))
            )
        }
    }
    Ok(())
}

pub fn load(pid: &str) -> App<V> {
    let mut data = db::data()?;
    let p = db::current(&mut data, pid)?;
    if !jobs(p).any(active) {
        return Ok(p.take());
    }
    db::edit(|data| {
        let p = db::current(data, pid)?;
        recover(p)?;
        Ok(p.clone())
    })
}
fn finish(p: &mut V, key: &str, event: Event, extra: V) -> App<()> {
    let job = &mut p["reviews"][key];
    let (state, series) = match machine::apply(job, event)? {
        Effect::FinishAuto(state) => (state, true),
        Effect::Finish(state) => (state, false),
        Effect::Work
        | Effect::RequestRebase
        | Effect::Observe
        | Effect::QueueVerification
        | Effect::SubmitOnce => return Err("Expected completed attempt".into()),
    };

    if event == Event::Lost && state == ReviewOutcome::Failed {
        job["gate"] = json!(Gate::Interrupted);
        job["failure_reason"] = json!("Worker stopped or expired");
    }
    timing::finish(job);
    job["activity_at"] = json!(now());
    // The result adapter can only add diagnostics or a confirmed receipt.
    for (key, value) in extra.as_object().into_iter().flatten() {
        if !matches!(
            key.as_str(),
            "error"
                | "failure_reason"
                | "gate"
                | "merge_block"
                | "files"
                | "conflict"
                | "require_ci"
                | "conflict_at"
                | "advanced_base_oid"
                | "revision_changed"
                | "commit"
                | "scan_merge"
        ) {
            return Err(format!("Unknown review result field {key}").into());
        }
        job[key] = value.clone();
    }
    if job["merge"] == true {
        if !matches!(state, ReviewOutcome::PreflightBlocked) && !yes(&job["review_outcome"]) {
            job["review_outcome"] = json!("Not completed");
        }
        job["merge_outcome"] = json!(match state {
            ReviewOutcome::Merged => "Merged",
            ReviewOutcome::VerifyMerge => "Uncertain",
            ReviewOutcome::Cancelled => "Cancelled",
            ReviewOutcome::ChangesRequested
            | ReviewOutcome::Unverified
            | ReviewOutcome::TestsFailed
            | ReviewOutcome::SupervisorFailed
            | ReviewOutcome::PreflightBlocked
            | ReviewOutcome::MergeBlocked
            | ReviewOutcome::Passed
            | ReviewOutcome::Failed => "Blocked",
        });
    }
    if matches!(state, ReviewOutcome::ChangesRequested) {
        if let Some(previous) = history::previous_blocked(p, &p["reviews"][key]) {
            p["reviews"][key]["previous_blocked"] = previous;
        }
    }
    backlog::index(p, key);
    if matches!(state, ReviewOutcome::Merged) {
        let url = field(&p["reviews"][key], "url")?.to_owned();
        incidents::observe(p, &url, incidents::Lifecycle::Merged);
    }
    if let Some(id) = p["reviews"][key]["waiting"].as_str().map(str::to_owned) {
        if let Some(r) = p["rebases"].get_mut(id.as_str()) {
            rebase::end_wait(r);
        }
    }
    if series {
        auto::finished(p, key, state)?;
    } else if p["reviews"][key]["auto"].is_null() {
        let job = &mut p["reviews"][key];
        if !remote(job)
            && Gate::read(job) == Gate::Pending
            && matches!(
                state,
                ReviewOutcome::PreflightBlocked | ReviewOutcome::MergeBlocked
            )
        {
            job["observe_after"] = json!(now());
            job["ci_poll"] = json!(0);
        } else if owner_action(job) != Feedback::None {
            feedback::enqueue(p, key);
        }
    } else {
        // Lost/cancelled malformed modes may retire but never continue.
        let job = &mut p["reviews"][key];
        job["invalid_auto"] = job["auto"].take();
        feedback::intervene(job);
    }
    incidents::published(p, key)?;
    let event = format!("Review {}", describe(&p["reviews"][key]));
    db::record(p, &event)
}

pub(crate) fn recover(p: &mut V) -> App<()> {
    use rustix::process::{test_kill_process, Pid};
    let mut stale = vec![];
    let mut workers = std::collections::HashMap::new();
    for job in jobs(p).filter(|j| active(j)) {
        if job["expires"].as_f64().is_some_and(|e| now() < e)
            && (lifecycle::parked(job)
                || queued(job)
                || job["worker"]
                    .as_i64()
                    .and_then(|id| i32::try_from(id).ok())
                    .filter(|id| *id > 0)
                    .and_then(Pid::from_raw)
                    .is_some_and(|pid| {
                        *workers
                            .entry(pid)
                            .or_insert_with(|| test_kill_process(pid).is_ok())
                    }))
        {
            continue;
        }
        stale.push(field(job, "id")?.to_owned());
    }
    for key in stale {
        finish(
            p,
            &key,
            Event::Lost,
            json!({"error":"Worker stopped or expired. Check GitHub before retrying."}),
        )?;
    }
    Ok(())
}
pub fn cancel(pid: &str, key: &str) -> App<String> {
    db::edit(|data| {
        let p = db::current(data, pid)?;
        if !cancellable(&p["reviews"][key]) {
            return Err(
                "Review already finished or merge committed to GitHub. Check status.".into(),
            );
        }
        if auto::waiting(&p["reviews"][key]) {
            auto::cancel(&mut p["reviews"][key])?;
            db::record(p, "Auto-merge cancelled")?;
        } else {
            finish(p, key, Event::Cancel, V::Null)?;
        }
        Ok(format!("Cancelled {key}"))
    })
}

fn verify_assignment<'a>(p: &'a V, job: &V) -> App<&'a V> {
    let lead = db::leader(p);
    let changed = |check: &str| {
        failed(
            "Lead changed",
            format!("Lead changed. Check {check}. Request a fresh review."),
        )
    };
    if lead.is_null() || lead["id"] != job["lead"] || lead["role_change"] != job["role"] {
        return Err(changed("lead assignment"));
    }
    if p["sid"] != job["sid"] || lead["window"] != job["window"] {
        return Err(changed("session or lead window"));
    }
    if lead["main_agent"] != job["agent"] || !yes(&job["agent"]["thread"]) {
        return Err(changed("main conversation assignment"));
    }
    if list(&job["owners"]).is_empty()
        || (!remote(job) && list(&job["owners"]).contains(&lead["id"]))
    {
        return Err(changed("independent PR ownership"));
    }
    Ok(lead)
}
fn verify_lead<'a>(p: &'a V, job: &V) -> App<&'a V> {
    let lead = verify_assignment(p, job)?;
    if !job["expires"].as_f64().is_some_and(|e| now() < e) {
        return Err(failed(
            "Review expired",
            "Review expired. Request a fresh review.",
        ));
    }
    auto::validate(p, job)?;
    Ok(lead)
}

fn live(job: &V) -> App<()> {
    let panes = routing::snapshot(field(job, "sid")?)
        .map_err(|e| failed("Lead unverified", format!("Lead pane lookup failed · {e}")))?;
    check_lead(job, &panes)
}

fn check_lead(job: &V, panes: &V) -> App<()> {
    let data = db::data()?;
    let p = &data[field(job, "project")?];
    let lead = verify_lead(p, job)?;
    let detail = || {
        let Some(pane) = list(panes)
            .iter()
            .find(|p| p["id"] == job["agent"]["block"])
        else {
            return "original pane unavailable";
        };
        if pane["window"] != job["window"] || !yes(&pane["codex"]) {
            "pane moved or Codex unavailable"
        } else if pane["pid"] != job["pid"] {
            "Codex process changed"
        } else if !yes(&pane["thread"]) {
            "missing or ambiguous named writer"
        } else if pane["thread"] != job["agent"]["thread"] {
            "primary thread changed"
        } else {
            "ambiguous lead conversation"
        }
    };
    if !roles::target(list(panes), lead).is_some_and(|a| {
        job["agent"]["block"] == a.block
            && job["pid"] == a.pid
            && job["agent"]["thread"] == a.thread
    }) {
        return Err(failed(
            "Lead unverified",
            format!("Lead unverified · {}", detail()),
        ));
    }
    if !remote(job)
        && list(&pr_cache::project(p)?["prs"])
            .iter()
            .any(|pr| same_pr(pr, job) && list(&pr["tasks"]).contains(&lead["name"]))
    {
        return Err(failed("Lead owns PR", "Choose an independent lead."));
    }
    Ok(())
}

const MAX_ACTIVE_REVIEWS: usize = 10;

fn check_capacity(project: &V, url: &str, remote_merge: bool) -> App<()> {
    if jobs(project)
        .filter(|job| {
            (active(job) || auto::waiting(job)) && (!remote_merge || job["merge"] != false)
        })
        .any(|job| string(&job["url"]).eq_ignore_ascii_case(url))
    {
        return Err("Review already running for this PR. Press i for details.".into());
    }
    if lifecycle::Slots::count(project).free() == 0 {
        return Err(format!(
            "{MAX_ACTIVE_REVIEWS} reviews running. No request queued. Retry when one finishes."
        )
        .into());
    }
    Ok(())
}

// Keep the launch private. Only the confirmation adapter may consume a
// prepared merge, and only once, against exactly the displayed revision.
pub struct MergePrompt {
    pub remote: bool,
    pub lead: String,
    pub head: String,
    pub base: String,
    pub limit: Option<u8>,
    pub risks: Vec<String>,
    pub resolve_once: bool,
    job: V,
}

impl MergePrompt {
    pub fn confirm(self) -> App<Option<background::Job<App<String>>>> {
        terminal::confirm_merge(move || submit(self.job))
    }
}

pub fn prepare_merge(lookup: Lookup, automatic: bool) -> App<MergePrompt> {
    let mut risks = lookup.risks.clone();
    if let Some(reason) = rebase::reason(&lookup.target) {
        risks.insert(0, reason);
    }
    let (lead, mut job) = prepare(lookup, true)?;
    let limit = if automatic {
        Some(auto::init(&mut job)?)
    } else {
        None
    };
    Ok(MergePrompt {
        limit,
        remote: remote(&job),
        lead: format!("{lead} · {}", Settings::saved(&job)?.label()),
        resolve_once: yes(&job["resolve_once"]),
        risks,
        head: field(&job, "head")?.into(),
        base: format!(
            "{} @ {}",
            field(&job, "base")?,
            &field(&job, "base_oid")?[..12]
        ),
        job,
    })
}

pub fn review_only(p: V, pr: V, settings: Settings) -> App<String> {
    submit(prepare(lookup_for(p, pr, settings, Route::Local, false)?, false)?.1)
}

// A cancelled preflight can finish in the background. Keep it read-only
// and bind both observations to the selection that started the lookup.
pub struct Lookup {
    order: graphql::LookupOrder,
    route: Route,
    settings: Settings,
    project: V,
    pr: V,
    panes: V,
    target: V,
    risks: Vec<String>,
}

pub fn lookup(p: V, pr: V, settings: Settings, route: Route) -> App<Lookup> {
    lookup_for(p, pr, settings, route, true)
}
fn lookup_for(p: V, pr: V, settings: Settings, route: Route, merge: bool) -> App<Lookup> {
    let lead = db::leader(&p);
    if !yes(&lead["window"]) {
        return Err("Choose a live project lead first.".into());
    }
    if route == Route::Local && list(&pr["tasks"]).contains(&lead["name"]) {
        return Err("Choose an independent lead to review this PR.".into());
    }
    let url = field(&pr, "url")?;
    if list(&pr["tasks"]).is_empty() || url.rsplit('/').next() != Some(&pulls::number(&pr)) {
        return Err("Cannot verify PR number or owner. Refresh checks.".into());
    }
    let sid = field(&p, "sid")?;
    let order = graphql::LookupOrder::begin()?;
    let (panes, target) = std::thread::scope(|scope| -> App<_> {
        let lookup = scope.spawn(|| match route {
            Route::Local => github::target(url),
            Route::Remote => github::remote_target(url),
        });
        let panes = routing::snapshot(sid)?;
        Ok((panes, lookup.join().map_err(|_| "PR lookup failed")?))
    })?;
    let target = target?;
    let risks = if merge && rebase::reason(&target).is_none() {
        rebase::predict(&p, &pr, &target)
            .unwrap_or_else(|_| vec!["Impact unavailable · refresh branch objects".into()])
    } else {
        vec![]
    };
    Ok(Lookup {
        order,
        route,
        settings,
        risks,
        project: p,
        pr,
        panes,
        target,
    })
}

fn prepare(lookup: Lookup, merge: bool) -> App<(String, V)> {
    let Lookup {
        order,
        route,
        settings,
        project: mut p,
        pr,
        panes,
        target,
        ..
    } = lookup;
    let url = field(&pr, "url")?;
    if merge {
        // Recover stale workers only after accepting the lookup. Recheck
        // under the insertion lock in case another client takes the slot.
        let current = load(field(&p, "id")?)?;
        check_capacity(&current, url, route == Route::Remote)?;
    }
    incidents::refresh(&p, incidents::Observed::read(order, &target))?;
    db::remember(&mut p, list(&panes))?;
    let lead = db::leader(&p);
    let Some(address) = roles::target(list(&panes), lead) else {
        let count = list(&panes)
            .iter()
            .filter(|v| yes(&v["codex"]) && v["window"] == lead["window"])
            .count();
        return Err(if count!=1{format!("Lead tab has {count} Codex panes. Select the lead task and press B to choose its main agent.")}
            else{"Cannot verify the lead agent. Resume it or select the lead task and press B.".into()}.into());
    };
    let (head, base, oid) = github::revision(&target);
    settings.check_target(string(base), merge)?;
    let key = uid();
    let pid = field(&p, "id")?;
    let owners = list(&pr["tasks"])
        .iter()
        .map(|name| Ok(db::task(&p, string(name))?["id"].clone()))
        .collect::<App<Vec<V>>>()?;
    let mut recipients = json!({});
    for id in &owners {
        let task = db::task(&p, string(id))?;
        recipients[string(id)] = task["main_agent"]["thread"].clone();
    }
    let resolve_once = if let [id] = owners.as_slice() {
        let t = db::task(&p, string(id))?;
        if merge
            && route == Route::Local
            && github::clean_start(&target, &t["branch"])
            && yes(&recipients[string(id)])
            && recipients[string(id)] != lead["main_agent"]["thread"]
        {
            json!({"branch":t["branch"],"root":t["root"],"agent":t["main_agent"],"window":t["window"]})
        } else {
            V::Null
        }
    } else {
        V::Null
    };
    let job = json!({"route":route,"settings":settings,"resolve_once":resolve_once,"owner_names":list(&pr["tasks"]).iter().map(string).collect::<Vec<_>>().join(", "),"recipients":recipients,"id":key,"project":pid,"sid":p["sid"],"lead":lead["id"],"role":lead["role_change"],
        "agent":lead["main_agent"],"window":lead["window"],"pid":address.pid,"owners":owners,"url":url,"head":head,
        "base":base,"base_oid":oid,"merge":merge,"state":"Queued"});
    incidents::check(&p, &job)?;
    Ok((field(lead, "name")?.into(), job))
}

fn submit(mut job: V) -> App<String> {
    let url = field(&job, "url")?.to_owned();
    let settings = Settings::verify(&job)?;
    if remote(&job) {
        job["state"] = json!("Queued remote merge");
    } else if settings != Settings::default() {
        job["state"] = json!("Queued with settings");
    }
    job["required"] = if job["merge"] == true {
        let pr = github::target(&url)?;
        if !github::clean_start(&pr, &job["resolve_once"]["branch"]) {
            remove(&mut job, "resolve_once");
        }
        if github::revision(&pr) != (&job["head"], &job["base"], &job["base_oid"]) {
            return Err("PR changed. Check the target branch and head before confirming.".into());
        }
        if remote(&job) {
            json!([])
        } else {
            fork::test_plan(&url)?
        }
    } else {
        json!([])
    };
    job["activity_at"] = json!(now());
    job["expires"] = json!(now() + 3600.0);
    let key = field(&job, "id")?.to_owned();
    let project = field(&job, "project")?.to_owned();
    let pid = project.as_str();
    db::edit(|data| {
        let current = db::current(data, pid)?;
        verify_lead(current, &job)?;
        Settings::verify(&job)?;
        recover(current)?;
        if job["merge"] == true && uncertain_for_url(current, &url).is_some() {
            return Err("Verify merge on GitHub before confirming again".into());
        }
        check_capacity(current, &url, remote(&job))?;
        incidents::check(current, &job)?;
        if !current["reviews"].is_null() && !current["reviews"].is_object() {
            return Err("Invalid review registry".into());
        }
        if !current["reviews"][&key].is_null() {
            return Err("Review key collision".into());
        }
        timing::start(&mut job, Stage::Queue);
        current["reviews"][&key] = job.clone();
        db::record(current, &format!("Review {}", describe(&job)))
    })?;
    daemon::start(&json!({"id":pid}), true)
        .map_err(|e| format!("Review {key} queued. Reopen Overview to resume. {e}"))?;
    Ok(format!("✓ Started {}", describe(&job)))
}

enum Progress<'a> {
    Reviewer(&'a str),
    Stage(Stage, Option<String>),
    RequireCi,
    Verdict(V),
    Tests(String, String, Gate),
    Verified,
    Submit,
}
fn update(job: &mut V, progress: Progress<'_>) -> App<()> {
    let mut next = job.clone();
    match progress {
        Progress::Reviewer(thread) => next["thread"] = json!(thread),
        Progress::Stage(stage, text) => {
            timing::start(&mut next, stage);
            if let Some(text) = text {
                next["phase"] = json!(text);
            }
        }
        Progress::RequireCi => next["require_ci"] = json!(true),
        Progress::Verdict(fields) => {
            timing::start(&mut next, Stage::Github);
            for (key, value) in fields.as_object().ok_or("Missing review evidence")? {
                if !matches!(
                    key.as_str(),
                    "phase"
                        | "observations"
                        | "coverage"
                        | "review_outcome"
                        | "approve"
                        | "passed"
                        | "commands"
                        | "summary"
                        | "tests"
                        | "findings"
                        | "finding_items"
                        | "blocking"
                        | "suggestions"
                        | "decisions"
                        | "resolved"
                        | "verification_blocker"
                        | "unverified"
                        | "reused_review"
                        | "reviewed_head"
                        | "reviewed_base_oid"
                        | "trusted_resolution"
                        | "thread"
                        | "verification"
                        | "series"
                        | "rebase_series"
                ) {
                    return Err(format!("Unexpected verdict field {key}").into());
                }
                next[key] = value.clone();
            }
        }
        Progress::Tests(results, hint, gate) => {
            next["supervisor_gate"] = json!(gate);
            next["verification"] = json!(results);
            next["supervisor_hint"] = json!(hint);
        }
        Progress::Verified => {
            timing::start(&mut next, Stage::Github);
            next["verified"] = json!(true);
            next["phase"] = json!("Checking merge gates");
        }
        Progress::Submit => {
            timing::start(&mut next, Stage::Merge);
            if ci::owns(field(job, "url")?) && !remote(job) {
                next["ci_verified"] = json!(true);
            }
            machine::apply(&mut next, Event::Submit)?;
        }
    }
    db::edit(|data| {
        let p = db::current(data, field(job, "project")?)?;
        let key = field(job, "id")?;
        let current = &p["reviews"][key];
        if current != job
            || !matches!(
                phase(current),
                Some(ReviewPhase::Reviewing | ReviewPhase::Verifying)
            )
            || current["worker"] != std::process::id()
        {
            return Err("Review no longer active".into());
        }
        verify_lead(p, current)?;
        if phase(&next) == Some(ReviewPhase::Merging) {
            if uncertain_for_url(p, field(job, "url")?).is_some() {
                return Err("Unresolved submission".into());
            }
            if incidents::grant_retired(p, key) {
                return Err(failed(
                    "PR closed or merged",
                    "PR closed or merged during review. Request a fresh review.",
                ));
            }
            Settings::verify(current)?;
        }
        auto::validate(p, &next)?;
        if yes(&job["waiting"]) {
            lifecycle::validate(p, job)?;
        }
        p["reviews"][key] = next.clone();
        Ok(())
    })?;
    *job = next;
    Ok(())
}

// Registry order is submission order. Never search past a newer local review,
// even if it failed. Remote merges never produce a local verdict.
fn prior_approval(project: &V, job: &V) -> Option<(V, Option<tempfile::TempDir>)> {
    let source = jobs(project).rev().find(|prior| {
        prior["id"] != job["id"]
            && !remote(prior)
            && same_pr(prior, job)
            && !(prior["merge"] == true
                && (matches!(outcome(prior), Some(ReviewOutcome::PreflightBlocked))
                    || (yes(&prior["reused_review"]) && prior["merge_outcome"] == "Blocked")))
    })?;
    if Settings::saved(source).ok()? != Settings::saved(job).ok()?
        || record::superseded(project, source)
        || !source["discussion"].is_null()
        || source["merge"] != false
        || !matches!(outcome(source), Some(ReviewOutcome::Passed))
        || source["review_outcome"] != "Approved"
        || source["unverified"] == true
        || ["project", "base", "lead", "role", "owners"]
            .iter()
            .any(|key| source[*key] != job[*key])
        || source["agent"]["thread"] != job["agent"]["thread"]
    {
        return None;
    }
    let mut evidence = fork::approval(source)?;
    let head = source["head"].as_str()?;
    if !github::oid(head) {
        return None;
    }
    if source["head"] == job["head"] && source["base_oid"] == job["base_oid"] {
        return Some((evidence, None));
    }
    let prepared = fork::replay(source, job, &mut evidence)?;
    evidence["reviewed_head"] = json!(head);
    evidence["reviewed_base_oid"] = source["base_oid"].clone();
    Some((evidence, Some(prepared)))
}

fn execute(job: &mut V, extra: &mut V, panes: &V) -> App<Option<ReviewOutcome>> {
    check_lead(job, panes)?;
    if ci::owns(field(job, "url")?) && job["required"] != json!([]) {
        return Err("Test policy changed. Request a fresh review.".into());
    }
    if remote(job) {
        let pr = github::verify_revision(job, extra)?;
        if let Err(reason) = github::remote_ready(&pr) {
            github::record_gate_failure(extra, reason);
            return Ok(Some(ReviewOutcome::PreflightBlocked));
        }
        update(
            job,
            Progress::Verdict(
                json!({"review_outcome":"GitHub approved","phase":"Checking remote merge gates"}),
            ),
        )?;
        return github::merge(github::authorize(job)?, extra).map(Some);
    }
    if phase(job) == Some(ReviewPhase::Verifying) {
        lifecycle::validate(&db::data()?[field(job, "project")?], job)?;
        let pr = github::verify_revision(job, extra)?;
        if let Err(reason) = github::verification_entry(job, &pr) {
            github::record_gate_failure(extra, reason);
            return Ok(Some(ReviewOutcome::MergeBlocked));
        }
        if job["require_ci"] != true && github::head_has_ci(&pr) {
            update(job, Progress::RequireCi)?;
        }
        return verify_and_merge(job, extra, None).map(Some);
    }
    if yes(&job["waiting"]) || yes(&job["resolution"]) {
        return Err("Cannot restart a merge continuation".into());
    }
    let start = github::verify_revision(job, extra)?;
    if job["merge"] == true {
        if let Err(reason) = github::preflight(&start) {
            github::record_gate_failure(extra, reason);
            return Ok(Some(ReviewOutcome::PreflightBlocked));
        }
    }
    let can_resolve = github::clean_start(&start, &job["resolve_once"]["branch"]);
    timing::enter(job, Stage::Checkout, None)?;
    // Only one-shot M may reuse a prior v approval.
    let approval = if job["merge"] == true && job["auto"].is_null() {
        prior_approval(&db::data()?[field(job, "project")?], job)
    } else {
        None
    };
    let (verdict, mut result, prepared) = match approval {
        Some((evidence, checkout)) => (fork::Verdict::Approved, evidence, checkout),
        None => {
            let (verdict, result) = fork::review(job)?;
            (verdict, result, None)
        }
    };
    result["phase"] = json!("Checking GitHub");
    let outcome = match verdict {
        fork::Verdict::ChangesRequested => ReviewOutcome::ChangesRequested,
        fork::Verdict::Unverified => ReviewOutcome::Unverified,
        fork::Verdict::TestsFailed => ReviewOutcome::TestsFailed,
        fork::Verdict::Approved => ReviewOutcome::Passed,
    };
    result["review_outcome"] = if matches!(outcome, ReviewOutcome::Passed) {
        json!("Approved")
    } else {
        json!(outcome)
    };
    update(job, Progress::Verdict(result))?;
    if matches!(outcome, ReviewOutcome::Passed) && job["merge"] == true {
        let observed = github::observe(job)?;
        if can_resolve && github::new_conflict(job, &observed) {
            let ci = !start["commits"]["nodes"][0]["commit"]["statusCheckRollup"].is_null();
            lifecycle::park(job, &observed, ci).map_err(|e| {
                if e.is::<CheckFailure>() {
                    e
                } else {
                    failed("Owner rebase stopped", e)
                }
            })?;
            return Ok(None);
        }
        let pr = github::check_revision(job, extra, observed)?;
        if let Err(reason) = github::verification_entry(job, &pr) {
            github::record_gate_failure(extra, reason);
            return Ok(Some(ReviewOutcome::MergeBlocked));
        }
        return verify_and_merge(job, extra, prepared).map(Some);
    }
    if matches!(
        outcome,
        ReviewOutcome::ChangesRequested | ReviewOutcome::TestsFailed
    ) {
        let pr = github::verify_target(job)?;
        if pr["baseRefOid"] != job["base_oid"] {
            extra["advanced_base_oid"] = pr["baseRefOid"].clone();
        }
    } else {
        github::verify_revision(job, extra)?;
    }
    Ok(Some(outcome))
}

pub(super) fn merge_target(job: &V) -> &V {
    job.get("resolution").unwrap_or(job)
}

fn verify_and_merge(
    job: &mut V,
    extra: &mut V,
    prepared: Option<tempfile::TempDir>,
) -> App<ReviewOutcome> {
    if ci::owns(field(job, "url")?) {
        return github::merge(github::authorize(job)?, extra);
    }
    if !fork::verify_tests(job, prepared)? {
        timing::enter(job, Stage::Github, None)?;
        github::verify_revision(job, extra)?;
        extra["gate"] = job["supervisor_gate"].clone();
        return Ok(ReviewOutcome::SupervisorFailed);
    }
    update(job, Progress::Verified)?;
    github::merge(github::authorize(job)?, extra)
}

// Both the legacy worker and the daemon reserve work under the registry lock.
fn claim_attempt(p: &mut V, key: &str) -> App<bool> {
    let job = &mut p["reviews"][key];
    if auto::running(job) && machine::apply(job, Event::Claim).is_ok() {
        return Ok(true);
    }
    finish(
        p,
        key,
        Event::Complete(ReviewOutcome::Failed),
        json!({"gate":Gate::Blocked,"failure_reason":"Invalid grant","error":"Invalid auto-merge grant or review mode"}),
    )?;
    Ok(false)
}

pub fn worker(pid: &str, key: &str) -> App<()> {
    let Some(job) = db::edit(|data| {
        let p = db::current(data, pid)?;
        let current = &mut p["reviews"][key];
        if phase(current) != Some(ReviewPhase::Starting)
            || current["worker"] != std::process::id()
            || current["id"] != key
            || current["project"] != pid
        {
            return Ok(None);
        }
        if !claim_attempt(p, key)? {
            return Ok(None);
        }
        let current = &mut p["reviews"][key];
        current["phase"] = json!("Preparing checkout");
        timing::start(current, Stage::Github);
        Ok(Some(current.clone()))
    })?
    else {
        return Ok(());
    };
    let panes = routing::snapshot(field(&job, "sid")?).unwrap_or_default();
    run_job(pid, key, job, &panes)
}

pub(crate) fn run_job(pid: &str, key: &str, mut job: V, panes: &V) -> App<()> {
    let mut extra = json!({});
    let event = match execute(&mut job, &mut extra, panes) {
        Ok(Some(state)) => Event::Complete(state),
        Ok(None) => return Ok(()),
        Err(e) => {
            let reason = e
                .downcast_ref::<CheckFailure>()
                .map(|failure| failure.reason)
                .unwrap_or_else(|| {
                    if job["verified"] == true {
                        "Authorization failed"
                    } else if job["review_outcome"] == "Approved"
                        && job["merge"] == true
                        && !ci::owns(string(&job["url"]))
                    {
                        "Supervisor verification failed"
                    } else {
                        "Reviewer failed"
                    }
                });
            extra["gate"] = json!(e
                .downcast_ref::<CheckFailure>()
                .map_or(Gate::Blocked, |f| f.gate));
            extra["failure_reason"] = json!(reason);
            extra["error"] = json!(e.to_string().chars().take(300).collect::<String>());
            if phase(&job) == Some(ReviewPhase::Merging) {
                Event::Lost
            } else {
                Event::Complete(ReviewOutcome::Failed)
            }
        }
    };
    db::edit(|data| {
        let p = db::current(data, pid)?;
        if p["reviews"][key] != job {
            return Ok(());
        }
        finish(p, key, event, extra)?;
        let record = &mut p["reviews"][key];
        if string(&record["decisions"])
            .trim_start()
            .starts_with("LEAD:")
        {
            record["escalated"] = json!(true);
            auto::escalate(record)?;
        }
        Ok(())
    })?;
    if event == Event::Complete(ReviewOutcome::Merged) {
        // Publish only after the receipt and its outbox have committed.
        let _ = pr_cache::merged(&job);
    }
    Ok(())
}

pub(crate) fn interrupt(pid: &str, key: &str) -> App<()> {
    db::edit(|data| {
        let p = db::current(data, pid)?;
        let job = &p["reviews"][key];
        if active(job) && job["worker"] == std::process::id() {
            finish(
                p,
                key,
                Event::Lost,
                json!({"error":"Review worker interrupted"}),
            )?;
        }
        Ok(())
    })
}

#[test]
fn pr_identity_preserves_repo_and_number() {
    let job = json!({"url":"https://github.com/Example/Repo/pull/1"});
    for (path, expected) in [
        ("example/repo/pull/1", true),
        ("example/repo/pull/2", false),
        ("example/other/pull/1", false),
        ("another/repo/pull/1", false),
    ] {
        assert_eq!(
            same_pr(&job, &json!({"url":format!("https://github.com/{path}")})),
            expected
        );
    }
    assert!(!same_pr(&V::Null, &V::Null));
}

#[test]
fn only_a_confirmed_merge_for_this_pr_clears_uncertainty_among_reviews() {
    let pr = json!({"state":"OPEN", "url":"https://github.com/example/repo/pull/1"});
    let mut project = json!({"reviews":{
        "first":{"state":"Verify merge", "url":pr["url"]},
        "second":{"state":"Passed", "url":pr["url"]},
        "third":{"state":"Merged", "url":"https://github.com/example/repo/pull/2"}
    }});
    assert!(uncertain_submission(&project, &pr).is_some());
    project["reviews"]["fourth"] = json!({"state":"Merged", "url":pr["url"]});
    assert!(uncertain_submission(&project, &pr).is_none());
}

#[test]
fn uncertainty_skips_settled_attempts_but_never_crosses_a_confirmed_merge() {
    let url = "https://github.com/example/repo/pull/1";
    let mut p = json!({"reviews":{}});
    for id in ["first", "second", "third"] {
        p["reviews"][id] = json!({"id":id,"state":"Verify merge","url":url,"activity_at":10});
    }
    let check = json!({"state":"OPEN","url":url,"githubObservedAt":20});
    for (settled, expected) in [
        (vec![], Some("third")),
        (vec!["third"], Some("second")),
        (vec!["third", "second"], Some("first")),
        (vec!["first", "second"], Some("third")),
        (vec!["first", "second", "third"], None),
    ] {
        p["merge_checks"] = json!({});
        for id in settled {
            p["merge_checks"][id] = check.clone();
        }
        assert_eq!(
            uncertain_for_url(&p, url).map(|j| string(&j["id"])),
            expected
        );
    }
    p["merge_checks"] = json!({});
    p["reviews"]["second"]["state"] = json!("Merged");
    assert_eq!(uncertain_for_url(&p, url).unwrap()["id"], "third");
    p["merge_checks"]["third"] = check;
    assert!(uncertain_for_url(&p, url).is_none());
}
