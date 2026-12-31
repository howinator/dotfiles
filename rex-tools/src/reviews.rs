//! Persisted, supervised Overview reviews. A review is bound to the original
//! independent lead, pane, PID, conversation, PR head, base and one supervisor.
pub mod chat;
mod fork;
mod github;
use super::*;
use registry as db;
use std::process::{Command, Stdio};
use support::*;

// A review can be started from a Git hook or an unusual shell environment.
// Scope Git to the disposable directory for both the worker and reviewer chat.
fn checkout_git(root: &std::path::Path) -> Command {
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

#[derive(Clone, Copy, PartialEq, serde::Deserialize)]
enum ReviewPhase {
    Starting,
    Reviewing,
    Merging,
}
fn phase(job: &V) -> Option<ReviewPhase> {
    serde_json::from_value(job["state"].clone()).ok()
}
pub fn active(job: &V) -> bool {
    phase(job).is_some()
}
pub fn cancellable(job: &V) -> bool {
    match phase(job) {
        Some(ReviewPhase::Starting | ReviewPhase::Reviewing) => true,
        Some(ReviewPhase::Merging) | None => false,
    }
}
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
enum ReviewOutcome {
    #[serde(rename = "Changes requested")]
    ChangesRequested,
    #[serde(rename = "Unverified checks")]
    Unverified,
    #[serde(rename = "Tests incomplete or failed")]
    TestsFailed,
    #[serde(rename = "Supervisor tests failed")]
    SupervisorFailed,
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
    Inform,
    None,
}
impl ReviewOutcome {
    fn feedback(self) -> Feedback {
        match self {
            Self::ChangesRequested | Self::TestsFailed | Self::SupervisorFailed => Feedback::Fix,
            Self::Passed | Self::Merged => Feedback::Inform,
            Self::Unverified | Self::Cancelled | Self::VerifyMerge | Self::Failed => Feedback::None,
        }
    }
}
fn outcome(job: &V) -> Option<ReviewOutcome> {
    serde_json::from_value(job["state"].clone()).ok()
}
fn needs_fix(job: &V) -> bool {
    outcome(job).is_some_and(|o| o.feedback() == Feedback::Fix)
}
pub fn jobs(p: &V) -> impl DoubleEndedIterator<Item = &V> {
    p["reviews"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
}
pub fn latest<'a>(p: &'a V, url: &str) -> Option<&'a V> {
    jobs(p)
        .rev()
        .find(|job| string(&job["url"]).eq_ignore_ascii_case(url))
}

pub fn describe(job: &V) -> String {
    let label = if phase(job) == Some(ReviewPhase::Reviewing) {
        job.get("phase").unwrap_or(&job["state"])
    } else {
        &job["state"]
    };
    let number = string(&job["url"]).rsplit('/').next().unwrap_or_default();
    format!("#{number} · {} · {}", string(label), string(&job["id"]))
}

pub fn report(job: &V) -> String {
    let mut lines = vec![
        describe(job),
        string(&job["url"]).to_owned(),
        format!(
            "{} → {} @ {}",
            string(&job["head"]),
            string(&job["base"]),
            string(&job["base_oid"])
        ),
        if job["merge"] == true {
            "Review and merge"
        } else {
            "Review only"
        }
        .into(),
    ];
    if needs_fix(job) {
        lines.push("Owner action · Verify actionable issues on this head, fix, test and push to this PR. Report the new head and test results for fresh review. Do not merge.".into())
    }
    if matches!(outcome(job), Some(ReviewOutcome::Unverified)) {
        lines.push("Request a fresh review. Run each reported check separately.".into());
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
    for key in [
        "thread",
        "summary",
        "tests",
        "verification",
        "findings",
        "feedback",
        "error",
        "commit",
    ] {
        if let Some(text) = job[key].as_str().filter(|t| !t.is_empty()) {
            lines.push(format!(
                "{}{} · {text}",
                key[..1].to_ascii_uppercase(),
                &key[1..]
            ))
        }
    }
    lines.join("\n")
}

pub fn cli(pid: &str, key: Option<&str>) -> App<()> {
    let project = load(pid)?;
    if let Some(key) = key {
        let job = project["reviews"].get(key).ok_or("Unknown review")?;
        for line in report(job).lines() {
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
fn finish(p: &mut V, key: &str, state: ReviewOutcome, extra: V) -> App<()> {
    let job = &mut p["reviews"][key];
    job["state"] = json!(state);
    extend(job, extra);
    let event = format!("Review {}", describe(job));
    db::record(p, &event)
}

fn recover(p: &mut V) -> App<()> {
    use rustix::process::{test_kill_process, Pid};
    let mut stale = vec![];
    for job in jobs(p).filter(|j| active(j)) {
        if job["expires"].as_f64().is_some_and(|e| now() < e)
            && job["worker"]
                .as_i64()
                .and_then(|id| i32::try_from(id).ok())
                .filter(|id| *id > 0)
                .and_then(Pid::from_raw)
                .is_some_and(|pid| test_kill_process(pid).is_ok())
        {
            continue;
        }
        stale.push((
            field(job, "id")?.to_owned(),
            if phase(job) == Some(ReviewPhase::Merging) {
                ReviewOutcome::VerifyMerge
            } else {
                ReviewOutcome::Failed
            },
        ))
    }
    for (key, state) in stale {
        finish(
            p,
            &key,
            state,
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
        finish(p, key, ReviewOutcome::Cancelled, V::Null)?;
        Ok(format!("Cancelled {key}"))
    })
}

fn verify_lead<'a>(p: &'a V, job: &V) -> App<&'a V> {
    let lead = db::leader(p);
    if lead.is_null()
        || p["sid"] != job["sid"]
        || lead["id"] != job["lead"]
        || lead["window"] != job["window"]
        || lead["role_change"] != job["role"]
        || lead["main_agent"] != job["agent"]
        || !yes(&job["agent"]["thread"])
        || list(&job["owners"]).is_empty()
        || list(&job["owners"]).contains(&lead["id"])
    {
        return Err("Lead changed. Request a fresh review.".into());
    }
    if !job["expires"].as_f64().is_some_and(|e| now() < e) {
        return Err("Review expired. Request a fresh review.".into());
    }
    Ok(lead)
}

fn live(job: &V) -> App<()> {
    let data = db::data()?;
    let p = &data[field(job, "project")?];
    let lead = verify_lead(p, job)?;
    let panes = routing::snapshot(field(job, "sid")?)?;
    let target = roles::target(list(&panes), lead);
    if !target.is_some_and(|a| {
        job["agent"]["block"] == a.block
            && job["pid"] == a.pid
            && job["agent"]["thread"] == a.thread
    }) {
        return Err("Original lead conversation unavailable.".into());
    }
    if list(&pr_cache::project(p)?["prs"]).iter().any(|pr| {
        string(&pr["url"]).eq_ignore_ascii_case(string(&job["url"]))
            && list(&pr["tasks"]).contains(&lead["name"])
    }) {
        return Err("Choose an independent lead.".into());
    }
    Ok(())
}

// The UI can consume this continuation at most once. All final checks and
// the locked worker launch stay on the far side of confirmation.
pub type SubmitReview<'a> = Box<dyn FnOnce() -> App<String> + 'a>;

pub fn request(
    p: &V,
    pr: &V,
    merge: bool,
    confirm: impl FnOnce(&str, &str, &str, SubmitReview<'_>) -> App<Option<String>>,
) -> App<Option<String>> {
    let lead = db::leader(p);
    if !yes(&lead["window"]) {
        return Err("Choose a live project lead first.".into());
    }
    if list(&pr["tasks"]).contains(&lead["name"]) {
        return Err("Choose an independent lead to review this PR.".into());
    }
    let url = field(pr, "url")?;
    if list(&pr["tasks"]).is_empty() || url.rsplit('/').next() != Some(&pulls::number(pr)) {
        return Err("Cannot verify PR number or owner. Refresh checks.".into());
    }
    let mut p = p.clone();
    let panes = routing::snapshot(field(&p, "sid")?)?;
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
    let target = github::get(url)?;
    let (head, base, oid) = github::revision(&target);
    let submit = || {
        if merge && github::revision(&github::get(url)?) != (head, base, oid) {
            return Err("PR changed. Check the target branch and head before confirming.".into());
        }
        let key = uid();
        let pid = field(&p, "id")?;
        let owners = list(&pr["tasks"])
            .iter()
            .map(|name| Ok(db::task(&p, string(name))?["id"].clone()))
            .collect::<App<Vec<V>>>()?;
        let required = if merge {
            fork::test_plan(url)?
        } else {
            json!([])
        };
        let mut job = json!({"id":key,"project":pid,"sid":p["sid"],"lead":lead["id"],"role":lead["role_change"],
        "agent":lead["main_agent"],"window":lead["window"],"pid":address.pid,"owners":owners,"url":url,"head":head,
        "base":base,"base_oid":oid,"merge":merge,"required":required,"expires":now()+3600.0,"state":"Starting"});
        db::edit(|data| {
            let current = db::current(data, pid)?;
            verify_lead(current, &job)?;
            recover(current)?;
            if jobs(current).any(|v| active(v) && string(&v["url"]).eq_ignore_ascii_case(url)) {
                return Err("Review already running for this PR.".into());
            }
            if jobs(current).filter(|v| active(v)).count() >= 3 {
                return Err("Three reviews running. Wait or cancel one.".into());
            }
            if !current["reviews"].is_null() && !current["reviews"].is_object() {
                return Err("Invalid review registry".into());
            }
            if !current["reviews"][&key].is_null() {
                return Err("Review key collision".into());
            }
            let mut child = Command::new(executable()?)
                .args(["supervisor", pid, &key])
                .current_dir(home())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            job["worker"] = json!(child.id());
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            current["reviews"][&key] = job.clone();
            db::record(current, &format!("Review {}", describe(&job)))
        })?;
        Ok(format!("✓ Started {}", describe(&job)))
    };
    if merge {
        confirm(
            field(lead, "name")?,
            string(head),
            &format!("{} @ {}", string(base), &string(oid)[..12]),
            Box::new(submit),
        )
    } else {
        submit().map(Some)
    }
}

fn update(job: &mut V, fields: V) -> App<()> {
    db::edit(|data| {
        let p = db::current(data, field(job, "project")?)?;
        let key = field(job, "id")?;
        let current = &p["reviews"][key];
        if current != job
            || phase(current) != Some(ReviewPhase::Reviewing)
            || current["worker"] != std::process::id()
        {
            return Err("Review no longer active".into());
        }
        verify_lead(p, current)?;
        extend(&mut p["reviews"][key], fields.clone());
        Ok(())
    })?;
    extend(job, fields);
    Ok(())
}

fn feedback(job: &V) -> App<String> {
    let data = db::data()?;
    let p = &data[field(job, "project")?];
    let panes = routing::snapshot(field(p, "sid")?)?;
    let mut results = vec![];
    for owner in list(&job["owners"]) {
        let t = db::task(p, string(owner))?;
        let name = field(t, "name")?;
        let Some(pane) = routing::main_pane(t, list(&panes)).filter(|pane| {
            !yes(&t["finished"])
                && !yes(&t["lead"])
                && yes(&t["main_agent"])
                && yes(&pane["pid"])
                && yes(&pane["thread"])
                && pane["thread"] != job["agent"]["thread"]
        }) else {
            results.push(format!("{name} unavailable"));
            continue;
        };
        let task = if needs_fix(job) {
            "Fix, test, push for re-review. No merge."
        } else {
            "Read only."
        };
        let message = format!("rex-project reviews {} · {task}", field(job, "id")?);
        let mut attempt = delivery::Attempt::new(pane, &message, None)?;
        let check = |_: &str| -> App<()> {
            let data = db::data()?;
            let current = &data[field(p, "id")?];
            if current["sid"] != p["sid"] || db::task(current, string(owner))? != t {
                return Err("Owner changed".into());
            }
            Ok(())
        };
        let sent = delivery::deliver(pane, delivery::Mode::Recorded(&mut attempt), check);
        let status = sent.and_then(|_| attempt.outcome(11)).ok();
        let state = status
            .as_ref()
            .map(|s| s.label())
            .unwrap_or(if attempt.started() {
                "unconfirmed"
            } else {
                "unsent"
            });
        let id = if attempt.started() {
            format!(" {}", attempt.key)
        } else {
            String::new()
        };
        results.push(format!("{name} {state}{id}"));
    }
    Ok(results.join(", "))
}

fn execute(job: &mut V, extra: &mut V) -> App<ReviewOutcome> {
    live(job)?;
    github::verify(job)?;
    let (verdict, mut result) = fork::review(job)?;
    result["phase"] = json!("Checking GitHub");
    update(job, result)?;
    let outcome = match verdict {
        fork::Verdict::ChangesRequested => ReviewOutcome::ChangesRequested,
        fork::Verdict::Unverified => ReviewOutcome::Unverified,
        fork::Verdict::TestsFailed => ReviewOutcome::TestsFailed,
        fork::Verdict::Approved if job["merge"] == true => return verify_and_merge(job, extra),
        fork::Verdict::Approved => ReviewOutcome::Passed,
    };
    github::verify(job)?;
    Ok(outcome)
}

fn verify_and_merge(job: &mut V, extra: &mut V) -> App<ReviewOutcome> {
    if !fork::verify_tests(job)? {
        github::verify(job)?;
        return Ok(ReviewOutcome::SupervisorFailed);
    }
    update(job, json!({"verified":true}))?;
    extra["commit"] = json!(github::merge(github::authorize(job)?)?);
    Ok(ReviewOutcome::Merged)
}

pub fn worker(pid: &str, key: &str) -> App<()> {
    rustix::process::setsid()?;
    let Some(mut job) = db::edit(|data| {
        let p = db::current(data, pid)?;
        let current = &mut p["reviews"][key];
        if phase(current) != Some(ReviewPhase::Starting)
            || current["worker"] != std::process::id()
            || current["id"] != key
            || current["project"] != pid
        {
            return Ok(None);
        }
        extend(
            current,
            json!({"state":"Reviewing","phase":"Preparing checkout"}),
        );
        Ok(Some(current.clone()))
    })?
    else {
        return Ok(());
    };
    let mut extra = json!({});
    let state = match execute(&mut job, &mut extra) {
        Ok(state) => state,
        Err(e) => {
            extra["error"] = json!(e.to_string().chars().take(300).collect::<String>());
            if phase(&job) == Some(ReviewPhase::Merging) {
                ReviewOutcome::VerifyMerge
            } else {
                ReviewOutcome::Failed
            }
        }
    };
    let finished = db::edit(|data| -> App<Option<V>> {
        let p = db::current(data, pid)?;
        if p["reviews"][key] != job {
            return Ok(None);
        }
        finish(p, key, state, extra)?;
        let current = &mut p["reviews"][key];
        if state.feedback() == Feedback::None {
            return Ok(None);
        }
        current["feedback"] = json!("Pending. Check rex-agent status before retrying.");
        Ok(Some(current.clone()))
    })?;
    if let Some(job) = finished {
        let status =
            feedback(&job).unwrap_or_else(|_| "Unconfirmed. Check rex-agent status.".into());
        db::edit(|data| {
            let p = db::current(data, pid)?;
            if p["reviews"][key]["worker"] == job["worker"] {
                p["reviews"][key]["feedback"] = json!(status)
            }
            Ok(())
        })?
    }
    Ok(())
}
