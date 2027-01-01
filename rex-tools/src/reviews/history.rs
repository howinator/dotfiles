//! Read-only views over the existing append-ordered review records.
use super::*;

pub enum View {
    Timeline,
    Full,
    Handoff,
}

pub(super) fn revision(job: &V) -> String {
    let short = |s: &V| string(s).chars().take(8).collect::<String>();
    format!(
        "{} → {} @ {}",
        short(&job["head"]),
        string(&job["base"]),
        short(&job["base_oid"])
    )
}

pub(super) fn sections(p: &V, job: &V, compact: bool) -> Vec<(&'static str, String)> {
    let mut result = Vec::new();
    if let Some(tip) = job["advanced_base_oid"].as_str().filter(|s| github::oid(s)) {
        result.push(("Base advanced", format!("The base moved to {tip}. Findings refer to the reviewed revision. Recheck them against the new base. Merging requires fresh review and checks.")));
    }
    let blocking = string(&job["blocking"]).trim();
    if !blocking.is_empty() {
        result.push(("Blocking", blocking.to_owned()));
    } else if compact {
        let label = if !job["blocking"].is_string() && needs_fix(job) {
            "Legacy report, verify findings and failed checks below."
        } else {
            "None reported"
        };
        result.push(("Blocking", label.into()));
    }
    for (key, label) in [
        ("verification_blocker", "Verification blocked"),
        ("findings", "Findings"),
        ("suggestions", "Non-blocking"),
        ("resolved", "Since last review"),
        ("decisions", "Decisions (reviewer account)"),
    ] {
        let text = string(&job[key]).trim();
        if !text.is_empty() {
            result.push((label, text.to_owned()));
        }
    }
    for (key, label) in [
        ("diagnostics", "Incomplete review coverage"),
        ("unverified", "Unverified evidence · lead review only"),
        ("path", "Affected paths"),
        ("existing", "Existing defects"),
    ] {
        if compact && matches!(key, "diagnostics" | "unverified") {
            continue;
        }
        let text = string(&job["coverage"][key]).trim();
        if !text.is_empty() {
            result.push((label, text.to_owned()));
        }
    }
    if let Some(body) = backlog::summary(p, job, compact) {
        result.push(("Optional backlog", body));
    }
    if let Some(body) = discussion::summary(p, job, compact) {
        result.push(("Finding discussion", body));
    }
    result
}

fn attempts<'a>(p: &'a V, url: &'a str) -> impl DoubleEndedIterator<Item = &'a V> {
    jobs(p).filter(move |j| string(&j["url"]).eq_ignore_ascii_case(url))
}

// Only distinct reviewed revisions are evidence of another fix round.
// Let the reader compare themes instead of guessing from word overlap.
pub(super) fn previous_blocked(p: &V, job: &V) -> Option<V> {
    attempts(p, job["url"].as_str()?)
        .rev()
        .filter(|prior| prior["head"] != job["head"] && github::oid(string(&prior["head"])))
        .find(|prior| {
            matches!(
                outcome(prior),
                Some(
                    ReviewOutcome::Passed | ReviewOutcome::Merged | ReviewOutcome::ChangesRequested
                )
            )
        })
        .filter(|prior| {
            needs_fix(prior) && yes(&prior["blocking"]) && !discussion::reconsider(prior)
        })
        .map(|prior| prior["id"].clone())
}

// A failed launch or cancellation must never erase a preceding review.
pub(super) fn handoff(p: &V, url: &str, rollouts: &chat::Rollouts) -> Option<String> {
    let j = attempts(p, url)
        .rev()
        .find(|j| {
            (outcome(j).is_some_and(|o| o.feedback() != Feedback::None)
                || !j["discussion"].is_null())
                && yes(&j["summary"])
        })
        .or_else(|| {
            attempts(p, url).rev().find(|j| {
                matches!(outcome(j), Some(ReviewOutcome::Unverified)) && yes(&j["summary"])
            })
        })?;
    let mut lines = vec![format!("{url} · {} · {}", string(&j["id"]), revision(j))];
    lines.extend(
        sections(p, j, true)
            .into_iter()
            .map(|(title, body)| format!("{title}\n{body}")),
    );
    if j["discussion"].is_null() {
        if let Some(prior) = attempts(p, url)
            .rev()
            .find(|prior| !prior["discussion"].is_null())
        {
            if let Some(body) = discussion::summary(p, prior, true) {
                lines.push(format!(
                    "Earlier discussion · {} · {}\n{body}",
                    string(&prior["id"]),
                    revision(prior)
                ));
            }
        }
    }
    if let Some(previous) = j["previous_blocked"].as_str() {
        lines.push(format!("Compare {previous} and this revision. If the same invariant failed twice, reassess the design and coverage. Separate duplicate attempts and delivery issues."));
    }
    if matches!(
        outcome(j),
        Some(ReviewOutcome::TestsFailed | ReviewOutcome::SupervisorFailed)
    ) || j["passed"] == false
    {
        lines.push(format!(
            "Blocking checks\n{}\n{}",
            string(&j["tests"]),
            string(&j["verification"])
        ));
    }
    if matches!(outcome(j), Some(ReviewOutcome::MergeBlocked)) {
        lines.push(format!(
            "GitHub gate after approval · {}",
            string(&j["error"])
        ));
    }
    if !j["blocking"].is_string() {
        lines.push(format!("Legacy summary\n{}", string(&j["summary"])));
    }
    if let Some(note) = rollouts.note(chat::original_review(p, j).unwrap_or(j)) {
        lines.push(note);
    }
    // The record carries every incomplete attempt, independently of which
    // review supplies the current actions and discussion above.
    let record = record::read(p, url, false);
    lines.extend([record.summary, record.detail]);
    Some(lines.join("\n"))
}

pub(super) fn full(p: &V, url: &str, rollouts: &chat::Rollouts) -> String {
    let record = record::read(p, url, true);
    let mut lines = vec![record.summary, record.detail];
    for j in attempts(p, url).filter(|j| !active(j)) {
        lines.push(report(p, j, false));
        if let Some(note) = rollouts.note(j) {
            lines.push(note);
        }
        lines.push(String::new());
    }
    lines.join("\n")
}

pub fn show(p: &V, query: &str, view: View) -> App<()> {
    let mut urls = std::collections::BTreeSet::new();
    for j in jobs(p) {
        let url = string(&j["url"]);
        if github::coordinates(url)
            .is_ok_and(|(_, _, n)| n == query || url.eq_ignore_ascii_case(query))
        {
            urls.insert(url.to_ascii_lowercase());
        }
    }
    let mut matches = urls.into_iter();
    let url = matches.next().ok_or("No reviews for this PR")?;
    if matches.next().is_some() {
        return Err("Ambiguous PR number. Use the full GitHub PR URL.".into());
    }
    let mut lines = vec![];

    match view {
        View::Handoff => lines.push(
            handoff(p, &url, &chat::Rollouts::history(p, &url))
                .ok_or("No conclusive review for this PR")?,
        ),
        View::Full => lines.push(full(p, &url, &chat::Rollouts::history(p, &url))),
        View::Timeline => {
            let count = attempts(p, &url).count();
            lines.push(format!(
                "{url} · {count} review{}",
                if count == 1 { "" } else { "s" }
            ));
            lines.push(record::read(p, &url, false).summary);
            for j in attempts(p, &url) {
                lines.push(format!("\n{} · {}", revision(j), describe(j)));
                let text = [
                    "error",
                    "blocking",
                    "verification_blocker",
                    "findings",
                    "summary",
                    "verification",
                ]
                .iter()
                .map(|k| string(&j[*k]).trim())
                .find(|s| !s.is_empty())
                .unwrap_or_default();
                if !text.is_empty() {
                    lines.push(terminal::clip(text, 240));
                }
                lines.extend(feedback::summary(j));
                if yes(&j["feedback"]) && j["feedback"].is_string() {
                    lines.push(string(&j["feedback"]).into());
                }
            }
        }
    }
    for line in lines.join("\n").lines() {
        println!("{}", terminal::clean(line));
    }
    Ok(())
}
