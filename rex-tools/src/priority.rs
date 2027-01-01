//! One policy for attention lists. Lower urgency keys come first. Only the
//! event driving an action dates it, so routine activity cannot bump a question.
use super::*;
use pulls::PrStatus;
use std::cmp::Reverse;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Priority {
    Answer,
    Failure,
    Changes,
    Review,
    Merge,
    Result,
    Routine,
    Finished,
}
use Priority::*;

#[derive(Clone, Copy, Debug)]
pub struct Next {
    pub priority: Priority,
    pub hint: &'static str,
    pub at: f64,
}
impl Next {
    fn new(priority: Priority, hint: &'static str, at: f64) -> Self {
        Self { priority, hint, at }
    }

    pub fn key(self) -> (Priority, Reverse<i64>) {
        (self.priority, Reverse((self.at * 1_000_000.) as i64))
    }

    // Filters move only routine work. A hidden question competes on the
    // same terms as a visible question, and history remains chronological.
    pub fn list_key(self, hidden: bool) -> (Priority, bool, Reverse<i64>) {
        (
            self.priority,
            hidden && self.priority == Routine,
            self.key().1,
        )
    }

    pub fn actionable(self) -> bool {
        self.priority < Routine
    }
}

fn date(pr: &V) -> f64 {
    ["updatedAt", "mergedAt", "closedAt", "createdAt"]
        .iter()
        .filter_map(|k| {
            let value = string(&pr[*k]);
            support::timestamp(value).or_else(|| {
                let day = chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
                Some(day.and_hms_opt(0, 0, 0)?.and_utc().timestamp() as f64)
            })
        })
        .fold(
            pr["reviewActivity"]
                .as_f64()
                .unwrap_or_default()
                .max(pr["localAt"].as_f64().unwrap_or_default()),
            f64::max,
        )
}

pub fn pull(pr: &V, stale: bool) -> Next {
    let (_, priority, hint) = pull_policy(pr, stale);
    Next::new(priority, hint, date(pr))
}

// Decide badge and action together. GitHub evidence sets the baseline badge.
// Local jobs can block readiness independently, even when the lookup fails.
pub(super) fn pull_policy(pr: &V, stale: bool) -> (PrStatus, Priority, &'static str) {
    use PrStatus::*;
    let base = match pulls::evidence(pr, stale) {
        pulls::Evidence::Calculating => Blocked,
        pulls::Evidence::Final(status) => status,
    };
    if matches!(string(&pr["state"]), "MERGED" | "CLOSED") {
        return (base, Finished, "");
    }
    let current = pr["state"] == "OPEN" && !stale && !yes(&pr["stale"]);
    let fresh = current && !yes(&pr["incomplete"]);
    let partial = current && !fresh;
    let alerts = pulls::alerts(pr);
    let changes = yes(&pr["rexChanges"]);
    let fixing = changes && yes(&pr["rexFixing"]);
    let verify = yes(&pr["rexVerify"]);
    let reviewing = yes(&pr["rexReview"]);
    let badge = if partial && yes(&pr["isDraft"]) {
        Draft
    } else if fresh && reviewing && !verify {
        Reviewing
    } else {
        match base {
            Ready if verify || changes || pulls::changes_requested(pr) => Blocked,
            Ready | Reviewing | Unknown | Blocked | Draft | Merged | Closed => base,
        }
    };

    // Review covers a pending review, and delivery covers local findings.
    // Neither resolves a failed check, conflict or an uncertain merge.
    let (priority, hint) = if verify {
        (Failure, "Verify merge")
    } else if current && alerts.ci {
        (Failure, "Fix CI")
    } else if current && alerts.conflict {
        (Failure, "Fix conflict")
    } else if (changes && !fixing) || (current && alerts.changes) {
        (Changes, "Revise PR")
    } else if current && alerts.attention {
        (Failure, "Check PR")
    } else if current && !yes(&pr["isDraft"]) && alerts.behind {
        (Changes, "Update base")
    } else if reviewing {
        (Routine, reviews::work_hint(pr).unwrap_or("Agent reviewing"))
    } else if current && !yes(&pr["isDraft"]) && alerts.review {
        (Review, "Review PR")
    } else if partial && badge == Draft && !fixing {
        (Routine, "Draft")
    } else if !fresh && !fixing {
        (Routine, "Refresh PR")
    } else {
        match badge {
            Ready => (Merge, "Merge ready"),
            Blocked | Draft | Unknown if fixing => (Routine, "Agent fixing"),
            Blocked | Draft if pr["checksState"] == "PENDING" => (Routine, "CI pending"),
            Blocked => (Routine, "PR blocked"),
            Draft => (Routine, "Draft"),
            Unknown => (Routine, "Check status"),
            Reviewing => (Routine, "Agent reviewing"),
            Closed | Merged => (Finished, ""),
        }
    };
    (badge, priority, hint)
}

// A busy pane alone doesn't establish that an agent is handling a PR.
// Require a fix request on this head delivered to the current working owner.
pub fn mark_fixes(prs: &mut [V], project: &V, rows: &[V]) {
    for pr in prs.iter_mut().filter(|pr| yes(&pr["rexChanges"])) {
        let Some(job) = reviews::outstanding_fix(project, pr) else {
            continue;
        };
        let fixing = rows.iter().any(|row| {
            let task = &row["task"];
            let receipt = &job["feedback"][string(&task["id"])];
            row["state"] == "working"
                && !yes(&task["finished"])
                && receipt["state"] == delivery::DeliveryOutcome::Received.label()
                && yes(&receipt["thread"])
                && receipt["thread"] == task["main_agent"]["thread"]
                && routing::main_pane(task, list(&row["panes"])).is_some()
        });
        pr["rexFixing"] = json!(fixing);
    }
}

pub fn pull_key(pr: &V, stale: bool) -> impl Ord {
    (
        pull(pr, stale).list_key(yes(&pr["hidden"])),
        string(&pr["url"]).to_lowercase(),
    )
}

pub fn sort_pulls(prs: &mut [V], stale: bool) {
    prs.sort_by_cached_key(|pr| pull_key(pr, stale));
}

pub fn work(agent: Option<AgentStatus>, stamp: f64, snapshot: &V) -> Next {
    use AgentStatus::*;
    let current = match agent {
        Some(Blocked) => Next::new(Answer, "Answer agent", stamp),
        Some(Error) => Next::new(Failure, "Check error", stamp),
        None => Next::new(Failure, "B · Set main agent", stamp),
        Some(Done) => Next::new(Result, "Read result", stamp),
        Some(Working | Idle | Shell | Unknown) => Next::new(Routine, "", stamp),
    };
    // A completed PR can date routine work, but cannot finish a live task.
    let mut next = current;
    for pr in list(&snapshot["prs"]) {
        let candidate = pull(pr, yes(&snapshot["stale"]));
        if candidate.actionable() && candidate.key() < next.key() {
            next = candidate;
        } else if next.priority == Routine {
            if candidate.priority == Routine
                && !matches!(agent, Some(Working))
                && (next.hint.is_empty() || candidate.at > next.at)
            {
                next.hint = candidate.hint;
            }
            next.at = next.at.max(candidate.at);
        }
    }
    next
}

pub fn session(row: &V) -> Next {
    let agent = |r: &V| Some(AgentStatus::from(string(&r["state"])));
    let mut next = for_agent(row, agent(row), &row["snapshot"]);
    // The parent has already resolved shared PRs. A child's local snapshot
    // can still describe an older head, so inherit only its agent activity.
    for child in list(&row["children"]) {
        let candidate = for_agent(child, agent(child), &V::Null);
        if candidate.key() < next.key() {
            next = candidate;
        }
    }
    next
}

fn for_agent(row: &V, agent: Option<AgentStatus>, snapshot: &V) -> Next {
    let mut next = work(agent, row["stamp"].as_f64().unwrap_or_default(), snapshot);
    if !next.actionable() {
        next.at = next
            .at
            .max(row["task"]["activity_at"].as_f64().unwrap_or_default());
    }
    next
}

pub fn task(row: &V, state: &session_rows::TaskState<'_>) -> Next {
    use session_rows::TaskState::*;
    let at = row["task"]["activity_at"].as_f64().unwrap_or_default();
    match state {
        Planned | Claimed(_) => Next::new(Routine, "", at),
        Waiting(_) => Next::new(Routine, "Wait · dependency", at),
        Completed(_) | Finished(_) | Cancelled | Closed => Next::new(Priority::Finished, "", at),
        Running { agent, .. } => for_agent(row, *agent, &row["snapshot"]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_win_and_recency_breaks_ties_until_resolved() {
        let mut rows = vec![
            json!({"session_id":"idle","state":"idle","stamp":90}),
            json!({"session_id":"new","state":"blocked","stamp":2}),
            json!({"session_id":"old","state":"blocked","stamp":1,"task":{"activity_at":100}}),
            json!({"session_id":"done","state":"done","stamp":80}),
            json!({"session_id":"error","state":"error","stamp":3}),
            json!({"session_id":"busy","state":"working","stamp":70}),
        ];
        let ids = |rows: &[V]| {
            rows.iter()
                .map(|r| r["session_id"].clone())
                .collect::<Vec<_>>()
        };
        index::order(&mut rows, false);
        assert_eq!(ids(&rows), ["new", "old", "error", "done", "idle", "busy"]);
        rows[0]["state"] = json!("idle");
        rows[0]["stamp"] = json!(110);
        index::order(&mut rows, false);
        assert_eq!(ids(&rows), ["old", "error", "done", "new", "idle", "busy"]);
    }

    #[test]
    fn pulls_follow_evidence_then_activity_then_url() {
        let mut prs = vec![
            json!({"url":"merged","state":"MERGED","mergedAt":"2026-12-31T00:00:00Z"}),
            json!({"url":"ci","checksState":"PENDING","updatedAt":"2026-11-01T00:00:00Z"}),
            json!({"url":"ready","checksState":"PASSED","isDraft":false,"reviewPending":false,"mergeStateStatus":"CLEAN","mergeable":"MERGEABLE"}),
            json!({"url":"review","reviewPending":true}),
            json!({"url":"changes","reviewDecision":"CHANGES_REQUESTED"}),
            json!({"url":"busy","rexReview":true,"reviewPending":true}),
            json!({"url":"b","checksState":"FAILED","refreshed_at":9999999999u64}),
            json!({"url":"a","checksState":"FAILED"}),
            json!({"url":"recent","checksState":"FAILED","updatedAt":"2025-01-01T00:00:00Z"}),
        ];
        for pr in &mut prs[1..] {
            pr["state"] = json!("OPEN");
        }
        sort_pulls(&mut prs, false);
        let urls = prs.iter().map(|p| string(&p["url"])).collect::<Vec<_>>();
        assert_eq!(
            urls,
            ["recent", "a", "b", "changes", "review", "ready", "ci", "busy", "merged"]
        );
        assert_eq!(pull(&prs[5], true).priority, Routine);
        assert_eq!(pull(&prs[7], false).hint, "Agent reviewing");
        prs[0]["checksState"] = json!("PENDING");
        prs[7]["rexReview"] = json!(false);
        prs[7]["checksState"] = json!("FAILED");
        sort_pulls(&mut prs, false);
        assert_eq!(prs[0]["url"], "a");
        assert_eq!(prs[2]["url"], "busy");
        assert_eq!(prs[7]["url"], "recent");
    }

    #[test]
    fn uncertain_merge_outranks_ready_even_with_incomplete_or_stale_data() {
        let ready = json!({"url":"ready","state":"OPEN","checksState":"PASSED","isDraft":false,
            "reviewPending":false,"mergeStateStatus":"CLEAN","mergeable":"MERGEABLE"});
        assert_eq!(pull(&ready, false).priority, Merge);
        let mut uncertain = ready.clone();
        uncertain["rexVerify"] = json!(true);
        assert_eq!(
            pulls::status(&uncertain, false).presentation(),
            PrStatus::Blocked.presentation()
        );
        let reviewing = json!({"state":"OPEN","rexReview":true});
        for pair in [
            [reviewing.clone(), uncertain.clone()],
            [uncertain.clone(), reviewing],
        ] {
            assert!(pulls::aggregate(&pair, false) == PrStatus::Blocked);
        }
        assert!(pulls::aggregate(&[ready.clone(), uncertain], false) == PrStatus::Blocked);
        for (stale, record_stale, incomplete) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            let mut current = ready.clone();
            current["stale"] = json!(record_stale);
            current["incomplete"] = json!(incomplete);
            current["rexVerify"] = json!(true);
            let action = pull(&current, stale);
            assert_eq!(action.hint, "Verify merge");
            assert!(action.key() < pull(&ready, false).key());
            current["rexVerify"] = json!(false);
            assert_eq!(pull(&current, stale).hint, "Refresh PR");
        }
        let merged = json!({"state":"MERGED","rexVerify":true});
        assert_eq!(pull(&merged, true).priority, Finished);
    }

    #[test]
    fn later_reviews_do_not_resolve_or_redate_an_uncertain_merge() {
        let mut project = json!({"reviews":{
            "uncertain":{"url":"PR","head":"a","state":"Verify merge","activity_at":42},
            "later":{"url":"pr","head":"a","state":"Cancelled","activity_at":88}
        }});
        let mut snapshot = json!({"refreshed_at":100,"prs":[{
            "url":"pr","headRefOid":"a","state":"OPEN","githubObservedAt":41
        }]});
        let next =
            |data: &V, p: &V| pull(&pr_cache::with_reviews(data.clone(), p)["prs"][0], false);
        for state in [
            "Cancelled",
            "Passed",
            "Failed",
            "Reviewing",
            "Changes requested",
        ] {
            project["reviews"]["later"]["state"] = json!(state);
            let action = next(&snapshot, &project);
            assert_eq!(action.hint, "Verify merge");
            assert_eq!(action.at, 42.);
        }
        project["reviews"]["later"]["state"] = json!("Merged");
        assert_ne!(next(&snapshot, &project).hint, "Verify merge");
        project["reviews"]["later"]["state"] = json!("Cancelled");
        snapshot["prs"][0]["headRefOid"] = json!("b");
        for at in [V::Null, json!(41), json!(42)] {
            snapshot["prs"][0]["githubObservedAt"] = at;
            assert_eq!(next(&snapshot, &project).hint, "Verify merge");
        }
        snapshot["prs"][0]["githubObservedAt"] = json!(43);
        assert_eq!(next(&snapshot, &project).hint, "Verify merge");
        snapshot["prs"][0]["headRefOid"] = json!("a");
        snapshot["prs"][0]["githubObservedAt"] = json!(43);
        snapshot["prs"][0]["incomplete"] = json!(true);
        assert_eq!(next(&snapshot, &project).hint, "Verify merge");
        snapshot["prs"][0]["incomplete"] = json!(false);
        assert_eq!(next(&snapshot, &project).hint, "Verify merge");
        snapshot["prs"][0]["state"] = json!("MERGED");
        assert_eq!(next(&snapshot, &project).priority, Finished);
    }

    #[test]
    fn unknown_head_cannot_resolve_merge_or_transfer_it_to_another_pr() {
        let project = json!({"reviews":{
            "attempt":{"url":"PR","head":"a","state":"Verify merge","activity_at":42},
            "other":{"url":"sibling","head":"a","state":"Merged"}
        }});
        // A newer observation time alone cannot identify the reviewed head.
        for head in [V::Null, json!(""), json!("  ")] {
            let snapshot = json!({"prs":[
                {"url":"pr","state":"OPEN","headRefOid":head,"githubObservedAt":43},
                {"url":"unrelated","state":"OPEN","incomplete":true}
            ]});
            let view = pr_cache::with_reviews(snapshot, &project);
            let action = pull(&view["prs"][0], false);
            assert_eq!(action.priority, Failure);
            assert_eq!(action.hint, "Verify merge");
            assert_eq!(action.at, 42.);
            assert_eq!(pull(&view["prs"][1], false).hint, "Refresh PR");
        }
    }

    #[test]
    fn fixing_only_downgrades_the_delivered_change_request() {
        let base = json!({"state":"OPEN","rexChanges":true,"rexFixing":true,
            "checksState":"PASSED","reviewPending":false,"isDraft":false,
            "mergeStateStatus":"CLEAN","mergeable":"MERGEABLE"});
        assert_eq!(pull(&base, false).priority, Routine);
        for (field, value, priority, hint) in [
            ("checksState", "FAILED", Failure, "Fix CI"),
            ("mergeable", "CONFLICTING", Failure, "Fix conflict"),
            ("mergeStateStatus", "DIRTY", Failure, "Fix conflict"),
            ("mergeStateStatus", "BEHIND", Changes, "Update base"),
            ("reviewDecision", "CHANGES_REQUESTED", Changes, "Revise PR"),
            ("reviewDecision", "REVIEW_REQUIRED", Review, "Review PR"),
        ] {
            let mut pr = base.clone();
            pr[field] = json!(value);
            let action = pull(&pr, false);
            assert_eq!((action.priority, action.hint), (priority, hint));
        }
    }

    #[test]
    fn partial_alerts_are_independent_of_prior_signals() {
        let cases = [
            (json!({"checksState":"FAILED","ci":"CI failed"}), "Fix CI"),
            (json!({"mergeable":"CONFLICTING"}), "Fix conflict"),
            (
                json!({"reviewDecision":"CHANGES_REQUESTED","review":"Changes requested"}),
                "Revise PR",
            ),
            (
                json!({"checksState":"PASSED","ci":"CI passed"}),
                "Refresh PR",
            ),
        ];
        for (i, (current, _)) in cases.iter().enumerate() {
            for (j, (prior, _)) in cases.iter().enumerate() {
                let mut pr = current.clone();
                pr["state"] = json!("OPEN");
                pr["incomplete"] = json!(true);
                pr["rexPriorAlerts"] = prior.clone();
                assert_eq!(pull(&pr, false).hint, cases[i.min(j)].1);
                assert_eq!(pull(&pr, true).hint, "Refresh PR");
                if i == 0 || j == 0 {
                    let details = attention::checks(&pr);
                    assert!(details.contains("CI failed") && !details.contains("CI passed"));
                    assert_eq!(details.contains("Last known CI"), i != 0);
                }
                pr["rexVerify"] = json!(true);
                assert_eq!(pull(&pr, false).hint, "Verify merge");
            }
        }
    }

    #[test]
    fn badge_and_action_matrix() {
        use PrStatus::*;
        let ready = (Merge, "Merge ready");
        let pending = (Routine, "CI pending");
        let review = (Review, "Review PR");
        let revise = (Changes, "Revise PR");
        let failed = (Failure, "Fix CI");
        let active = (Routine, "Agent reviewing");
        let fixing = (Routine, "Agent fixing");
        let refresh = (Routine, "Refresh PR");
        // Columns: no job, active review, findings, delivered fix, then the
        // last two with another review running on the same head.
        // Every row also runs with an outstanding merge and all freshness modes.
        let cases = [
            (
                "PASSED",
                "APPROVED",
                [ready, active, revise, fixing, revise, active],
            ),
            (
                "PENDING",
                "APPROVED",
                [pending, active, revise, fixing, revise, active],
            ),
            (
                "PASSED",
                "REVIEW_REQUIRED",
                [review, active, revise, review, revise, active],
            ),
            (
                "PENDING",
                "REVIEW_REQUIRED",
                [review, active, revise, review, revise, active],
            ),
            ("PASSED", "CHANGES_REQUESTED", [revise; 6]),
            ("PENDING", "CHANGES_REQUESTED", [revise; 6]),
            ("FAILED", "APPROVED", [failed; 6]),
            ("FAILED", "REVIEW_REQUIRED", [failed; 6]),
            ("FAILED", "CHANGES_REQUESTED", [failed; 6]),
        ];
        for (ci, decision, expected) in cases {
            for (column, (reviewing, changes, working)) in [
                (false, false, false),
                (true, false, false),
                (false, true, false),
                (false, true, true),
                (true, true, false),
                (true, true, true),
            ]
            .into_iter()
            .enumerate()
            {
                for verify in [false, true] {
                    for (stale, record, incomplete) in [
                        (false, false, false),
                        (true, false, false),
                        (false, true, false),
                        (false, false, true),
                    ] {
                        let pr = json!({"state":"OPEN","isDraft":false,"checksState":ci,
                            "reviewDecision":decision,"reviewPending":decision != "APPROVED",
                            "attention":ci == "FAILED" || decision == "CHANGES_REQUESTED",
                            "mergeStateStatus":"CLEAN","mergeable":"MERGEABLE",
                            "stale":record,"incomplete":incomplete,"rexReview":reviewing,
                            "rexChanges":changes,"rexFixing":working,"rexVerify":verify});
                        let unavailable = stale || record || incomplete;
                        let action = if verify {
                            (Failure, "Verify merge")
                        } else if stale
                            || record
                            || (incomplete && ci != "FAILED" && decision == "APPROVED")
                        {
                            [refresh, active, revise, fixing, revise, active][column]
                        } else {
                            expected[column]
                        };
                        let badge = if unavailable {
                            Unknown
                        } else if verify {
                            Blocked
                        } else if reviewing {
                            Reviewing
                        } else if action == ready {
                            Ready
                        } else {
                            Blocked
                        };
                        let next = pull(&pr, stale);
                        assert_eq!(
                            (pulls::status(&pr, stale).icon(), next.priority, next.hint),
                            (badge.icon(), action.0, action.1),
                            "snapshot stale={stale}, {pr}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn pending_checks_do_not_hide_human_actions() {
        let mut pr =
            json!({"state":"OPEN","checksState":"PENDING","reviewDecision":"REVIEW_REQUIRED"});
        assert_eq!(pull(&pr, false).priority, Review);
        pr["reviewDecision"] = V::Null;
        pr["reviewPending"] = json!(true);
        assert_eq!(pull(&pr, false).priority, Review);
        pr["mergeStateStatus"] = json!("BEHIND");
        assert_eq!(pull(&pr, false).hint, "Update base");
        pr["reviewPending"] = json!(false);
        assert_eq!(pull(&pr, false).priority, Changes);
        pr["mergeStateStatus"] = json!("CLEAN");
        assert_eq!(pull(&pr, false).priority, Routine);
        assert_eq!(pull(&pr, false).hint, "CI pending");
    }

    #[test]
    fn partial_base_update_keeps_its_priority_without_certifying_readiness() {
        let mut pr = json!({"state":"OPEN","mergeStateStatus":"BEHIND","isDraft":false,
            "checksState":"PENDING","reviewPending":true,"incomplete":true});
        for state in [json!("BEHIND"), V::Null, json!("UNKNOWN")] {
            pr["mergeStateStatus"] = state;
            pr["rexPriorAlerts"] = json!({"mergeStateStatus":"BEHIND"});
            pr["isDraft"] = json!(false);
            for reviewing in [false, true] {
                pr["rexReview"] = json!(reviewing);
                let next = pull(&pr, false);
                assert_eq!((next.priority, next.hint), (Changes, "Update base"));
                assert!(pulls::status(&pr, false) != PrStatus::Ready);
                for (key, value, hint) in [
                    ("checksState", json!("FAILED"), "Fix CI"),
                    ("mergeable", json!("CONFLICTING"), "Fix conflict"),
                    ("reviewDecision", json!("CHANGES_REQUESTED"), "Revise PR"),
                    ("rexVerify", json!(true), "Verify merge"),
                ] {
                    let mut other = pr.clone();
                    other[key] = value;
                    assert_eq!(pull(&other, false).hint, hint);
                }
            }
            pr["rexReview"] = json!(false);
            assert_eq!(pull(&pr, true).hint, "Refresh PR");
            pr["isDraft"] = json!(true);
            assert_eq!(pull(&pr, false).hint, "Draft");
        }
        pr["isDraft"] = json!(false);
        pr["mergeStateStatus"] = json!("CLEAN");
        assert_eq!(pull(&pr, false).hint, "Review PR");
    }

    #[test]
    fn active_review_cannot_hide_failure_on_a_new_or_unknown_head() {
        let project = json!({"reviews":{"job":{"url":"pr","state":"Reviewing",
            "head":"a","activity_at":42}}});
        let snapshot =
            json!({"prs":[{"url":"pr","headRefOid":"a","state":"OPEN","checksState":"FAILED"}]});
        let mut view = pr_cache::with_reviews(snapshot, &project);
        assert_eq!(pull(&view["prs"][0], false).hint, "Fix CI");
        assert_eq!(pull(&view["prs"][0], false).at, 42.);
        for head in [json!("b"), V::Null] {
            view["prs"][0]["headRefOid"] = head;
            let refreshed = pr_cache::with_reviews(view.clone(), &project);
            let next = pull(&refreshed["prs"][0], false);
            assert_eq!(next.priority, Failure);
            assert_eq!(next.hint, "Fix CI");
            assert_eq!(next.at, 0.);
        }
    }

    #[test]
    fn only_a_substantive_verdict_on_the_same_head_replaces_findings() {
        let mut project = json!({"reviews":{
            "finding":{"url":"PR","head":"a","state":"Changes requested","activity_at":42},
            "other":{"url":"pr","head":"b","state":"Passed"},
            "sibling":{"url":"other","head":"a","state":"Passed"},
            "later":{"url":"pr","head":"a","activity_at":99}
        }});
        let snapshot = json!({"prs":[{"url":"pr","headRefOid":"a","state":"OPEN",
            "checksState":"PASSED","isDraft":false,"reviewPending":false,
            "mergeStateStatus":"CLEAN","mergeable":"MERGEABLE"}]});
        for state in [
            "Cancelled",
            "Failed",
            "Unverified checks",
            "Preflight blocked",
            "Tests incomplete or failed",
        ] {
            project["reviews"]["later"]["state"] = json!(state);
            let view = pr_cache::with_reviews(snapshot.clone(), &project);
            let pr = &view["prs"][0];
            assert_eq!(pull(pr, false).hint, "Revise PR");
            assert_eq!(pull(pr, false).at, 42.);
            assert!(pulls::status(pr, false) == PrStatus::Blocked);
        }
        project["reviews"]["later"]["state"] = json!("Changes requested");
        let view = pr_cache::with_reviews(snapshot.clone(), &project);
        assert_eq!(pull(&view["prs"][0], false).at, 99.);
        project["reviews"]["later"]["state"] = json!("Merge blocked");
        project["reviews"]["later"]["review_outcome"] = json!("Approved");
        assert!(reviews::outstanding_fix(&project, &snapshot["prs"][0]).is_none());
    }

    #[test]
    fn stale_failures_yield_to_findings_but_partial_failures_still_count() {
        let project = json!({"reviews":{"job":{"url":"pr","state":"Changes requested",
            "head":"a","activity_at":42}}});
        let data = json!({"prs":[{"url":"pr","headRefOid":"a","state":"OPEN",
            "checksState":"FAILED","attention":true}]});
        let view = pr_cache::with_reviews(data, &project);
        let pr = &view["prs"][0];
        assert_eq!(pull(pr, false).hint, "Fix CI");
        for (stale, record_stale, incomplete) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            let mut current = pr.clone();
            current["stale"] = json!(record_stale);
            current["incomplete"] = json!(incomplete);
            if incomplete {
                assert_eq!(pull(&current, stale).hint, "Fix CI");
                current["checksState"] = json!("UNKNOWN");
                current["attention"] = json!(false);
            }
            let action = pull(&current, stale);
            assert_eq!(
                (action.priority, action.hint, action.at),
                (Changes, "Revise PR", 42.)
            );
            current["rexFixing"] = json!(true);
            assert_eq!(pull(&current, stale).hint, "Agent fixing");
            for head in [json!("b"), V::Null] {
                current["headRefOid"] = head;
                let refreshed = pr_cache::with_reviews(json!({"prs":[current]}), &project);
                assert_eq!(pull(&refreshed["prs"][0], stale).hint, "Refresh PR");
            }
        }
    }

    #[test]
    fn review_feedback_only_applies_to_its_head() {
        let mut project = json!({"reviews":{
            "job":{"url":"pr","state":"Changes requested","head":"a","activity_at":42},
            "later":{"url":"pr","state":"Cancelled","head":"a","activity_at":99}
        }});
        let snapshot = json!({"prs":[{"url":"pr","headRefOid":"a","state":"OPEN"}]});
        let mut view = pr_cache::with_reviews(snapshot, &project);
        assert_eq!(pull(&view["prs"][0], false).priority, Changes);
        assert_eq!(pull(&view["prs"][0], false).at, 42.);
        project["reviews"]["later"]["feedback"] =
            json!({"t":{"thread":"agent","state":"verified received"}});
        let mut row = json!({"state":"working","task":{"id":"t","window":"w",
            "main_agent":{"thread":"agent","block":"pane"}},
            "panes":[{"codex":true,"window":"w","id":"pane","thread":"agent"}]});
        let prs = view["prs"].as_array_mut().unwrap();
        mark_fixes(prs, &project, std::slice::from_ref(&row));
        assert_eq!(pull(&prs[0], false).hint, "Revise PR");
        project["reviews"]["job"]["feedback"] = project["reviews"]["later"]["feedback"].take();
        mark_fixes(prs, &project, std::slice::from_ref(&row));
        assert_eq!(pull(&prs[0], false).hint, "Agent fixing");
        row["state"] = json!("idle");
        mark_fixes(prs, &project, &[row]);
        assert_eq!(pull(&prs[0], false).priority, Changes);
        view["prs"][0]["headRefOid"] = json!("b");
        let refreshed = pr_cache::with_reviews(view, &project);
        assert_eq!(pull(&refreshed["prs"][0], false).priority, Routine);
        assert_eq!(pull(&refreshed["prs"][0], false).at, 0.);
    }

    #[test]
    fn project_inherits_child_action_and_finished_tasks_stay_last() {
        let mut row = json!({"state":"idle","stamp":100,
            "snapshot":{"prs":[{"state":"OPEN","reviewPending":true}]},
            "children":[
            {"state":"done","stamp":30},
            {"state":"idle","snapshot":{"prs":[{"state":"OPEN","rexVerify":true}]}}
        ]});
        assert_eq!(session(&row["children"][1]).hint, "Verify merge");
        assert_eq!(session(&row).priority, Review);
        row["snapshot"]["prs"][0]["state"] = json!("MERGED");
        assert_eq!(session(&row).priority, Result);
        use session_rows::TaskState;
        let finished = json!({"task":{"activity_at":200},"state":"blocked"});
        assert_eq!(
            task(&finished, &TaskState::Finished("finished")).priority,
            Finished
        );
        assert_eq!(
            task(&row, &TaskState::Waiting(vec!["base"])).priority,
            Routine
        );
    }
}
