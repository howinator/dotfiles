//! Diagnostic only. Close the active interval under the same registry lock
//! as cancellation, recovery or completion, including after worker death.
use super::*;

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Stage {
    Queue,
    Checkout,
    Reviewer,
    Supervisor,
    CiWait,
    Github,
    Merge,
}

const STAGES: &[&str] = &[
    "queue",
    "checkout",
    "reviewer",
    "supervisor",
    "ciwait",
    "github",
    "merge",
];
const LIMIT: u64 = 3_600_000;

pub(super) fn elapsed(start: &V, end: f64) -> Option<u64> {
    Some(((end - start.as_f64()?) * 1000.).clamp(0., LIMIT as f64) as u64)
}

fn transition(job: &V, next: Option<Stage>, at: f64) -> V {
    let mut times = json!({});
    let active = &job["timer"];
    for &name in STAGES {
        let old = job["timings_ms"][name].as_u64();
        let delta = (active["stage"] == name)
            .then(|| elapsed(&active["since"], at))
            .flatten();
        if old.is_some() || delta.is_some() {
            times[name] = json!(old
                .unwrap_or_default()
                .saturating_add(delta.unwrap_or_default())
                .min(LIMIT));
        }
    }
    json!({"timings_ms":times, "timer":next.map(|stage| json!({"stage":stage,"since":at}))})
}

pub(crate) fn start(job: &mut V, stage: Stage) {
    let fields = transition(job, Some(stage), now());
    extend(job, fields);
}

pub(super) fn enter(job: &mut V, stage: Stage, mut fields: V) -> App<()> {
    extend(&mut fields, transition(job, Some(stage), now()));
    update(job, fields)
}

pub(super) fn finish(job: &mut V) {
    if job["timer"].is_object() {
        let fields = transition(job, None, now());
        extend(job, fields);
        remove(job, "timer");
    }
}

pub(super) fn describe(job: &V) -> Option<String> {
    let parts: Vec<_> = STAGES
        .iter()
        .filter_map(|name| {
            let ms = job["timings_ms"][name].as_u64().filter(|n| *n <= LIMIT)?;
            Some(format!("{name} {ms}"))
        })
        .collect();
    (!parts.is_empty()).then(|| format!("Timing (ms) · {}", parts.join(" · ")))
}

#[test]
fn timing_is_bounded_and_optional() {
    assert!(describe(&json!({})).is_none());
    let mut job = json!({"timer":{"stage":"queue","since":1.0}});
    let next = transition(&job, Some(Stage::Checkout), 2.5);
    extend(&mut job, next);
    let next = transition(&job, Some(Stage::Github), 2.);
    extend(&mut job, next);
    let next = transition(&job, None, 99999.);
    assert_eq!(
        next["timings_ms"],
        json!({"queue":1500,"checkout":0,"github":LIMIT})
    );
    assert!(describe(&json!({"timings_ms":{"private":9,"merge":"secret"}})).is_none());
}
