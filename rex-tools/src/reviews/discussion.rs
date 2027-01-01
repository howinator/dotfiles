//! Findings belong to one immutable report. Discussion never edits the report,
//! its verification evidence, or its approval.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Severity {
    Blocking,
    Optional,
    Withdrawn,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Decision {
    Respond,
    Maintain,
    Withdraw,
    Downgrade,
    Upgrade,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    decision: Decision,
    reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    upgrade: Option<V>,
}

impl Reply {
    fn apply(&self, level: Severity) -> App<Severity> {
        if self.reason.trim().is_empty() || self.reason.len() > 8192 {
            return Err("Missing or excessive reviewer rationale".into());
        }
        if let Some(evidence) = &self.upgrade {
            if !matches!(self.decision, Decision::Upgrade) {
                return Err("Unexpected blocker evidence".into());
            }
            coverage::stored_upgrade(evidence)?;
        }
        match self.decision {
            Decision::Respond | Decision::Maintain => Ok(level),
            Decision::Withdraw => Ok(Severity::Withdrawn),
            Decision::Upgrade if level == Severity::Optional => Ok(Severity::Blocking),
            Decision::Downgrade if level == Severity::Blocking => Ok(Severity::Optional),
            Decision::Upgrade | Decision::Downgrade => Err("Invalid reclassification".into()),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Intent {
    Clarify,
    Alternative,
    Disagree,
    Accept,
}

#[derive(Serialize, Deserialize)]
struct Turn {
    owner: String,
    intent: Intent,
    evidence: String,
    reviewer: Option<String>,
    reply: Option<Reply>,
}

struct Finding<'a> {
    id: String,
    text: &'a str,
    level: Severity,
    turns: Vec<Turn>,
    closed: bool,
    escalate: bool,
}

impl Finding<'_> {
    fn record(&mut self, turn: Turn) -> App<()> {
        if self.closed {
            return Err("Discussion closed. Check the report.".into());
        }
        match (&turn.intent, &turn.reply) {
            (Intent::Accept, None) => self.closed = true,
            (Intent::Accept, Some(_)) => return Err("Unexpected reply".into()),
            (_, None) => self.escalate = self.level == Severity::Blocking,
            (_, Some(reply)) => {
                self.level = reply.apply(self.level)?;
                self.closed = self.level == Severity::Withdrawn;
                self.escalate = self.turns.len() == 1 && self.level == Severity::Blocking;
            }
        }
        self.turns.push(turn);
        self.closed |= self.turns.len() >= 2 || self.escalate;
        Ok(())
    }

    fn describe(&self) -> String {
        let mut lines = vec![format!(
            "{} · {} · {}",
            self.id,
            string(&json!(self.level)),
            self.text
        )];
        for turn in &self.turns {
            lines.push(format!(
                "Owner {} · {} · {}",
                turn.owner,
                string(&json!(turn.intent)),
                turn.evidence
            ));
            if let Some(reply) = &turn.reply {
                lines.push(format!(
                    "Reviewer · {} · {}",
                    string(&json!(reply.decision)),
                    reply.reason
                ));
                if let Some(evidence) = &reply.upgrade {
                    // record() validated each turn before rendering.
                    lines.push(coverage::stored_upgrade(evidence).expect("validated upgrade"));
                }
            } else if !matches!(turn.intent, Intent::Accept) {
                lines.push("Reviewer unavailable or invalid reply. Disposition unchanged.".into());
            }
        }
        if self.escalate {
            lines.push("Lead decision required. No automatic resolution.".into());
        }
        lines.join("\n")
    }
}

fn findings(job: &V) -> App<Vec<Finding<'_>>> {
    let mut result = vec![];
    for (key, prefix, level) in [
        ("blocking", "B", Severity::Blocking),
        ("suggestions", "S", Severity::Optional),
    ] {
        let section = &job["finding_items"][key];
        if section.is_null() && string(&job[key]).trim().is_empty() {
            continue;
        }
        let items = Vec::<&str>::deserialize(section)
            .map_err(|_| "Finding boundaries unavailable. Request a fresh structured review.")?;
        if items.join("\n") != job[key] || items.iter().any(|s| s.trim().is_empty()) {
            return Err("Finding text changed. Request a fresh structured review.".into());
        }
        for (index, text) in items.into_iter().enumerate() {
            let id = format!("{prefix}{}", index + 1);
            let mut finding = Finding {
                id: id.clone(),
                text,
                level,
                turns: vec![],
                closed: false,
                escalate: false,
            };
            if let Some(value) = job["discussion"].get(&id) {
                for turn in Vec::<Turn>::deserialize(value)? {
                    finding.record(turn)?;
                }
            }
            result.push(finding);
        }
    }
    Ok(result)
}

pub(super) fn entries(job: &V) -> App<Vec<(String, Severity, &str)>> {
    Ok(findings(job)?
        .into_iter()
        .map(|f| (f.id, f.level, f.text))
        .collect())
}

pub(super) fn planning_items(job: &V) -> App<Vec<(String, &str, bool)>> {
    Ok(findings(job)?
        .into_iter()
        // Keep the identity of a former suggestion through reclassification.
        .filter(|f| f.level == Severity::Optional || job["backlog"][&f.id].is_object())
        .map(|f| (f.id, f.text, f.level == Severity::Optional))
        .collect())
}

pub(super) fn reconsider(job: &V) -> bool {
    matches!(outcome(job), Some(ReviewOutcome::ChangesRequested))
        && job["escalated"] != true
        && !string(&job["blocking"]).trim().is_empty()
        && findings(job).is_ok_and(|items| {
            items
                .iter()
                .all(|f| !f.escalate && f.level != Severity::Blocking)
        })
}

pub(super) fn summary(p: &V, job: &V, compact: bool) -> Option<String> {
    let Ok(items) = findings(job) else {
        return Some(
            "Finding boundaries or discussion unavailable. Request a fresh structured review."
                .into(),
        );
    };
    let mut lines: Vec<_> = items
        .iter()
        .filter(|f| !compact || !f.turns.is_empty())
        .map(Finding::describe)
        .collect();
    if lines.is_empty() {
        return None;
    }
    if !compact && eligible(job) {
        let key = string(&job["id"]);
        lines.push(format!("Owner · rex-project discuss {key} FINDING clarify|alternative|disagree|accept 'evidence' · Two exchanges maximum. Original verdict above is unchanged."));
        if reconsider(job)
            && auto::fixing(job)
            && auto::fix_receipt(p, job) == auto::FixReceipt::Informed
        {
            lines.push(format!(
                "Request fresh review without a push · rex-project review-ready {key} {}",
                string(&job["head"])
            ));
        } else if job["auto"].is_null() && !job["discussion"].is_null() {
            lines.push("Use v for fresh review, including on this head. Merge requires separate authorization.".into());
        }
    }
    Some(lines.join("\n"))
}

fn eligible(job: &V) -> bool {
    agents::uuid(string(&job["thread"]))
        && !remote(job)
        && job["escalated"] != true
        && job["reused_review"].is_null()
        && (job["auto"].is_null() || auto::fixing(job))
        && matches!(
            outcome(job),
            Some(
                ReviewOutcome::Passed
                    | ReviewOutcome::ChangesRequested
                    | ReviewOutcome::TestsFailed
                    | ReviewOutcome::Unverified
                    | ReviewOutcome::SupervisorFailed
                    | ReviewOutcome::MergeBlocked
            )
        )
}

fn validate(p: &V, job: &V, key: &str) -> App<()> {
    let lead = db::leader(p);
    if job["project"] != p["id"]
        || job["sid"] != p["sid"]
        || job["id"] != key
        || job["lead"] != lead["id"]
        || job["agent"] != lead["main_agent"]
        || job["role"] != lead["role_change"]
        || latest(p, field(job, "url")?) != Some(job)
        || !eligible(job)
    {
        return Err("Discussion unavailable or superseded. Check the latest report.".into());
    }
    Ok(())
}

pub fn run(p: &V, here: &V, key: &str, id: &str, action: &str, evidence: &str) -> App<()> {
    let job = &p["reviews"][key];
    validate(p, job, key)?;
    let _guard = lock(
        &db::dir(p)?.join(format!("discussion-{}.lock", db::key(&job["id"])?)),
        false,
    )?;
    let owner = auto::sender(p, here, job)?;
    let intent: Intent = serde_json::from_value(json!(action))?;
    if evidence.trim().is_empty() || evidence.len() > 8192 {
        return Err("Supply evidence (1–8192 bytes)".into());
    }
    let mut finding = findings(job)?
        .into_iter()
        .find(|f| f.id == id && !f.closed)
        .ok_or("Unknown or closed finding")?;
    github::verify_revision(job, &mut json!({}))?;
    let mut turn = Turn {
        owner: field(owner, "id")?.into(),
        intent,
        evidence: evidence.into(),
        reviewer: None,
        reply: None,
    };
    if !matches!(turn.intent, Intent::Accept) {
        let context = json!({
            "finding":finding.text, "id":id, "severity":finding.level,
            "prior":finding.turns, "intent":turn.intent, "evidence":evidence
        });
        if let Ok(answer) = fork::reply(job, &context) {
            if let Ok(reply) = Reply::deserialize(&answer["reply"]) {
                // Older stored upgrades embedded evidence in the rationale.
                // Require separate evidence only at the live reply boundary.
                if (!matches!(reply.decision, Decision::Upgrade)
                    || reply
                        .upgrade
                        .as_ref()
                        .is_some_and(|v| coverage::blocker_text(v).is_ok()))
                    && reply.apply(finding.level).is_ok()
                {
                    turn.reviewer = Some(field(&answer, "thread")?.into());
                    turn.reply = Some(reply);
                }
            }
        }
    }
    finding.record(turn)?;
    github::verify_revision(job, &mut json!({}))?;
    auto::sender(p, here, job)?;
    let result = db::edit(|data| {
        let current = db::current(data, field(p, "id")?)?;
        let live = &current["reviews"][key];
        validate(current, live, key)?;
        let mut expected = job.clone();
        // A lead hook may have acknowledged the report during the fork.
        if live["reported"] == true {
            expected["reported"] = json!(true);
        }
        if auto::fixing(job) {
            for name in ["poll", "attempts", "failures", "blocker"] {
                if let Some(value) = live["auto"].get(name) {
                    expected["auto"][name] = value.clone()
                }
            }
        }
        if live != &expected || db::task(current, field(owner, "id")?)? != owner {
            return Err("Review or owner changed. Check the report.".into());
        }
        let record = &mut current["reviews"][key];
        record["discussion"][id] = json!(finding.turns);
        if finding.escalate {
            record["escalated"] = json!(true);
            auto::escalate(record)?;
        }
        backlog::index(current, key);
        let record = &current["reviews"][key];
        let mut body = summary(current, record, false).ok_or("Missing discussion")?;
        if let Some(plans) = backlog::summary(current, record, false) {
            body.push('\n');
            body.push_str(&plans);
        }
        if reconsider(record) {
            incidents::acknowledge(current, key, field(owner, "id")?);
        }
        let status = if finding.escalate {
            "needs lead decision"
        } else {
            "updated"
        };
        db::record(current, &format!("Review {key} finding {id} {status}"))?;
        Ok(body)
    })?;
    for line in result.lines() {
        println!("{}", terminal::clean(line))
    }
    if finding.escalate {
        daemon::start(p, true)?
    }
    Ok(())
}
