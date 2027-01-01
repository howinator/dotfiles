//! Pure policy. Only the I/O adapter can turn a probe request into evidence.
use super::{App, Status, LIMIT, PERIOD};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Mode {
    Duplicate,
    Moved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) enum State {
    Unbound,
    Active(Mode),
    Moving,
    Backoff { mode: Mode, failures: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Original,
    MissingWindow,
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Enroll,
    Poll,
    Begin,
    Confirm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Evidence {
    Request,
    Live(Status),
    Disconnected,
    Replaced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    Check(Action, Evidence),
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Effect {
    Keep,
    Probe,
    Save(State, Option<Status>),
    Retire,
}

pub(super) fn transition(state: State, event: Event, source: Source, age: u64) -> App<Effect> {
    use Action::*;
    use Effect::*;
    use Evidence::*;
    use Mode::*;
    use State::*;
    let illegal = || -> App<Effect> { Err("Invalid remote binding transition".into()) };
    let (action, evidence) = match event {
        Event::Failed => {
            return match state {
                Moving => Ok(Retire),
                Unbound | Active(_) | Backoff { .. } => illegal(),
            }
        }
        Event::Check(action, evidence) => (action, evidence),
    };
    let original = source == Source::Original;
    let valid = source != Source::Invalid;
    let (target, failures) = match (state, action) {
        (Unbound, Enroll) if original => (Active(Duplicate), 0),
        (Unbound, Enroll | Poll | Begin | Confirm) => return illegal(),
        (
            Active(Duplicate)
            | Backoff {
                mode: Duplicate, ..
            },
            Enroll,
        ) if original => (Active(Duplicate), 0),
        (Active(_) | Backoff { .. } | Moving, Enroll) => return illegal(),
        (Active(Duplicate), Begin) if original => (Moving, 0),
        (Moving, Begin) if original && age < 120 => return Ok(Keep),
        (Active(_) | Moving | Backoff { .. }, Begin) => return illegal(),
        (Moving, Confirm) if valid && age < 120 => (Active(Moved), 0),
        (Active(Moved) | Backoff { mode: Moved, .. }, Confirm) if valid => return Ok(Keep),
        (Active(_) | Moving | Backoff { .. }, Confirm) => return illegal(),
        (Moving, Poll) => return Ok(if valid && age < 120 { Keep } else { Retire }),
        (Active(mode), Poll) | (Backoff { mode, .. }, Poll) => {
            if !valid || (mode == Duplicate && !original) {
                return Ok(Retire);
            }
            let failures = if let Backoff { failures, .. } = state {
                failures
            } else {
                0
            };
            if failures >= LIMIT {
                return illegal();
            }
            if age < PERIOD << failures {
                return Ok(Keep);
            }
            (Active(mode), failures)
        }
    };
    match evidence {
        Request => Ok(Probe),
        Live(status) => Ok(Save(target, (target != Moving).then_some(status))),
        Replaced => Ok(Retire),
        Disconnected => match (action, target) {
            (Poll, Active(mode)) if failures + 1 < LIMIT => Ok(Save(
                Backoff {
                    mode,
                    failures: failures + 1,
                },
                None,
            )),
            (Poll, Active(_)) => Ok(Retire),
            (Poll, Moving | Unbound | Backoff { .. }) => illegal(),
            (Enroll | Begin | Confirm, Active(_) | Backoff { .. } | Moving | Unbound) => {
                Err("Destination verification unavailable".into())
            }
        },
    }
}
