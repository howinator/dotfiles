//! Pure attempt policy. The registry adapter commits the returned phase and
//! effect reservation together. No transition performs I/O or grants a PUT.
use super::*;
use ReviewPhase::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Mode {
    Review,
    Once,
    RemoteOnly,
    Auto,
}
impl Mode {
    pub fn read(j: &V) -> App<Self> {
        let route = match j.get("route") {
            None => Route::Local, // legacy local jobs
            Some(value) => serde_json::from_value(value.clone())?,
        };
        match (route, &j["merge"], j["auto"].is_null()) {
            (Route::Remote, V::Bool(true), true) => Ok(Self::RemoteOnly),
            (Route::Local, V::Bool(true), true) => Ok(Self::Once),
            (Route::Local, V::Bool(true), false) => Ok(Self::Auto),
            (Route::Local, V::Bool(false) | V::Null, true) => Ok(Self::Review),
            _ => Err("Invalid auto-merge grant or review mode".into()),
        }
    }
    fn local_merge(self) -> bool {
        match self {
            Self::Once | Self::Auto => true,
            Self::Review | Self::RemoteOnly => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub(super) enum Gate {
    CiFailed,
    Rebase,
    Approval,
    Protection,
    Assertion,
    Timeout,
    Pending,
    Error,
    Unknown,
    Offline,
    BaseMoved,
    Interrupted,
    Blocked,
}
impl Gate {
    pub fn read(job: &V) -> Self {
        if let Some(g) = job.get("gate") {
            return serde_json::from_value(g.clone()).unwrap_or(Self::Blocked);
        }
        // #113 serialized the label alone. Only decode it for old records.
        match string(&job["failure_reason"]) {
            "Conflicts" | "Branch behind" => Self::Rebase,
            "CI failed" => Self::CiFailed,
            "CI pending" => Self::Pending,
            "CI error" => Self::Error,
            "Mergeability unknown" => Self::Unknown,
            "GitHub unavailable" => Self::Offline,
            "PR base changed" => Self::BaseMoved,
            "Worker stopped or expired" => Self::Interrupted,
            _ => Self::Blocked,
        }
    }
    pub fn waiting(self) -> bool {
        match self {
            Self::Pending | Self::Error | Self::Unknown => true,
            Self::Offline
            | Self::BaseMoved
            | Self::Interrupted
            | Self::Blocked
            | Self::Rebase
            | Self::Approval
            | Self::Protection
            | Self::Assertion
            | Self::Timeout
            | Self::CiFailed => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Event {
    Claim,
    Conflict,
    Attested,
    Pending,
    ChecksPassed,
    Submit,
    Cancel,
    Lost,
    Complete(ReviewOutcome),
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Effect {
    Work,
    RequestRebase,
    Observe,
    QueueVerification,
    SubmitOnce,
    Finish(ReviewOutcome),
    FinishAuto(ReviewOutcome),
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Change {
    pub phase: Option<ReviewPhase>,
    pub effect: Effect,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Evidence {
    None,
    Approved,
    Tested,
    RemoteApproval,
}
impl Evidence {
    fn read(j: &V) -> Self {
        if remote(j) && j["review_outcome"] == "GitHub approved" {
            Self::RemoteApproval
        } else if j["approve"] == true && j["passed"] == true && j["review_outcome"] == "Approved" {
            if j["verified"] == true || j["ci_verified"] == true {
                Self::Tested
            } else {
                Self::Approved
            }
        } else {
            Self::None
        }
    }
}

pub(super) fn transition(
    mode: Mode,
    from: ReviewPhase,
    proof: Evidence,
    event: Event,
) -> App<Change> {
    use Effect::*;
    use Event::*;
    use ReviewOutcome::*;
    let local = mode.local_merge();
    let worker = matches!(from, Reviewing | Verifying);
    // End the attempt before handing its result to the series. Only A
    // may schedule another attempt, including after a lost worker.
    let terminal = |result| {
        (
            None,
            match mode {
                Mode::Auto => FinishAuto(result),
                Mode::Review | Mode::Once | Mode::RemoteOnly => Finish(result),
            },
        )
    };
    let (phase, effect) = match event {
        Claim
            if from == Starting
                || (from == Remote && mode == Mode::RemoteOnly)
                || (matches!(from, Queued | Configured) && mode != Mode::RemoteOnly) =>
        {
            (Some(Reviewing), Work)
        }
        Claim if from == ReadyToVerify && local && proof == Evidence::Approved => {
            (Some(Verifying), Work)
        }
        Conflict if from == Reviewing && local && proof == Evidence::Approved => {
            (Some(WaitingForOwner), RequestRebase)
        }
        Attested if from == WaitingForOwner && local && proof == Evidence::Approved => {
            (Some(WaitingForChecks), Observe)
        }
        Pending if matches!(from, WaitingForOwner | WaitingForChecks) && local => {
            (Some(from), Observe)
        }
        ChecksPassed if from == WaitingForChecks && local && proof == Evidence::Approved => {
            (Some(ReadyToVerify), QueueVerification)
        }
        Submit
            if match proof {
                Evidence::Tested => worker && local,
                Evidence::RemoteApproval => from == Reviewing && mode == Mode::RemoteOnly,
                Evidence::None | Evidence::Approved => false,
            } =>
        {
            (Some(Merging), SubmitOnce)
        }
        Cancel if from != Merging => terminal(Cancelled),
        Lost => terminal(if from == Merging { VerifyMerge } else { Failed }),
        Complete(result)
            if match result {
                Merged | VerifyMerge => from == Merging && mode != Mode::Review,
                Cancelled => false,
                Passed => from == Reviewing && mode == Mode::Review,
                ChangesRequested | Unverified | TestsFailed => {
                    from == Reviewing && mode != Mode::RemoteOnly
                }
                SupervisorFailed => worker && local,
                MergeBlocked => (worker || from == WaitingForChecks) && mode != Mode::Review,
                PreflightBlocked => from == Reviewing && mode != Mode::Review,
                Failed => from != Merging,
            } =>
        {
            terminal(result)
        }
        Claim | Conflict | Attested | Pending | ChecksPassed | Submit | Cancel | Complete(_) => {
            return Err("Illegal review transition".into())
        }
    };
    Ok(Change { phase, effect })
}

pub(super) fn decide(j: &V, event: Event) -> App<Change> {
    let from = phase(j).ok_or("Review already finished")?;
    // A malformed grant may still be retired safely.
    let mode = match event {
        Event::Cancel | Event::Lost | Event::Complete(ReviewOutcome::Failed) => {
            Mode::read(j).unwrap_or(Mode::Review)
        }
        Event::Claim
        | Event::Conflict
        | Event::Attested
        | Event::Pending
        | Event::ChecksPassed
        | Event::Submit
        | Event::Complete(_) => Mode::read(j)?,
    };
    transition(mode, from, Evidence::read(j), event)
}
pub(super) fn apply(j: &mut V, event: Event) -> App<Effect> {
    let change = decide(j, event)?;
    j["state"] = match change.effect {
        Effect::Finish(result) | Effect::FinishAuto(result) => json!(result),
        Effect::Work
        | Effect::Observe
        | Effect::QueueVerification
        | Effect::SubmitOnce
        | Effect::RequestRebase => json!(change.phase.ok_or("Missing review phase")?),
    };
    Ok(change.effect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Effect::*;
    use Event::*;
    use Evidence::{Approved, RemoteApproval, Tested};
    use Mode::*;

    #[test]
    fn legal_attempts_and_forbidden_shortcuts() {
        for mode in [Review, Once, RemoteOnly, Auto] {
            for phase in [
                Queued,
                Configured,
                Remote,
                Starting,
                Reviewing,
                WaitingForOwner,
                WaitingForChecks,
                ReadyToVerify,
                Verifying,
                Merging,
            ] {
                for proof in [Evidence::None, Approved, Tested, RemoteApproval] {
                    let run = |event| transition(mode, phase, proof, event);
                    let end = if mode == Auto { FinishAuto } else { Finish };
                    for result in [ReviewOutcome::PreflightBlocked, ReviewOutcome::MergeBlocked] {
                        let legal = mode != Review
                            && (phase == Reviewing
                                || result == ReviewOutcome::MergeBlocked
                                    && matches!(phase, Verifying | WaitingForChecks));
                        assert_eq!(
                            run(Complete(result)).ok(),
                            legal.then_some(Change {
                                phase: None,
                                effect: end(result)
                            })
                        );
                    }
                    assert_eq!(run(Cancel).is_ok(), phase != Merging);
                    assert_eq!(
                        run(Lost).unwrap().effect,
                        end(if phase == Merging {
                            ReviewOutcome::VerifyMerge
                        } else {
                            ReviewOutcome::Failed
                        })
                    );
                    let local = matches!(mode, Once | Auto);
                    assert_eq!(
                        run(Submit).is_ok(),
                        local && matches!(phase, Reviewing | Verifying) && proof == Tested
                            || mode == RemoteOnly && phase == Reviewing && proof == RemoteApproval
                    );
                    for (event, expected, next, effect) in [
                        (Conflict, Reviewing, WaitingForOwner, RequestRebase),
                        (Attested, WaitingForOwner, WaitingForChecks, Observe),
                        (
                            ChecksPassed,
                            WaitingForChecks,
                            ReadyToVerify,
                            QueueVerification,
                        ),
                    ] {
                        let change = run(event).ok();
                        assert_eq!(
                            change,
                            (local && phase == expected && proof == Approved).then_some(Change {
                                phase: Some(next),
                                effect
                            })
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn single_use_and_legacy_records() {
        let mut j = json!({"state":"ReadyToVerify","merge":true,"review_outcome":"Approved","approve":true,"passed":true});
        assert_eq!(apply(&mut j, Claim).unwrap(), Work);
        assert!(apply(&mut j, Claim).is_err());
        assert!(apply(&mut j, Submit).is_err());
        j["verified"] = json!(true);
        assert_eq!(apply(&mut j, Submit).unwrap(), SubmitOnce);
        for event in [Submit, Claim, Cancel, Complete(ReviewOutcome::Passed)] {
            assert!(apply(&mut j, event).is_err());
        }
        assert_eq!(
            apply(&mut j, Lost).unwrap(),
            Finish(ReviewOutcome::VerifyMerge)
        );
        for event in [Lost, Submit, Cancel, Claim] {
            assert!(apply(&mut j, event).is_err())
        }
        assert_eq!(
            Gate::read(&json!({"failure_reason":"CI failed"})),
            Gate::CiFailed
        );
        assert_eq!(
            Gate::read(&json!({"gate":"Pending","failure_reason":"CI failed"})),
            Gate::Pending
        );
    }
}
