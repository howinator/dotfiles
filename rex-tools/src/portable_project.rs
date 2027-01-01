//! Owner-only enrollment. The daemon polls a read-only projection, independently
//! of the review queue. Neither the remote script nor the cache owns a task.
use crate::{daemon, registry, support::*, ProjectId, TaskId, V};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path, process::Command, sync::mpsc, thread, time::Duration};

mod lifecycle;
use lifecycle::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    project: String,
    generation: String,
}

#[derive(Clone, Copy, Debug)]
pub enum MoveOutcome {
    VerifiedSourceClosed,
    Failed,
}

const FILE: &str = "portable-tabs.json";
const PERIOD: u64 = 15;
const LIMIT: u8 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Unknown,
    Idle,
    Working,
    Done,
    Error,
    Blocked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tab {
    session: String,
    window: String,
    blocks: Vec<String>,
}

fn id(s: &str, prefix: &str) -> bool {
    s.strip_prefix(prefix).is_some_and(|v| {
        v.len() == 36
            && v.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
    })
}

impl Tab {
    fn validate(&mut self) -> App<()> {
        self.blocks.sort();
        if !id(&self.session, "session:")
            || !id(&self.window, "window:")
            || !(1..=64).contains(&self.blocks.len())
            || !self.blocks.iter().all(|b| id(b, "block:"))
            || self.blocks.windows(2).any(|w| w[0] == w[1])
        {
            return Err("Invalid remote tab identity".into());
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Reply {
    Closed {
        closed: bool,
    },
    Live {
        session: String,
        window: String,
        blocks: Vec<String>,
        status: Status,
    },
}

fn probe(host: &str, tab: &Tab) -> App<Reply> {
    let out = checked(
        Command::new("rex")
            .env_remove("REX_BLOCK")
            .env_remove("REX_SESSION")
            .env_remove("REX_CLIENT")
            .args([
                "-S",
                host,
                "--autostart=false",
                "--timeout",
                "4s",
                "do",
                "-s",
                &tab.session,
                "-e",
                include_str!("portable_project.lua"),
                "--args",
                "-",
                "--json",
            ]),
        Some(&serde_json::to_string(tab)?),
        6,
    )?;
    Ok(serde_json::from_str(&out)?)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    binding: Binding,
    owner_session: String,
    task: String,
    source_window: String,
    host: String,
    tab: Tab,
    status: Option<Status>,
    checked: u64,
    state: State,
}

impl Entry {
    fn source(&self, p: &V) -> Source {
        if p["id"] != self.binding.project || p["sid"] != self.owner_session {
            return Source::Invalid;
        }
        let mut matches = crate::list(&p["tasks"])
            .iter()
            .filter(|t| t["id"] == self.task);
        let Some(t) = matches.next() else {
            return Source::Invalid;
        };
        if matches.next().is_some() || crate::yes(&t["finished"]) || crate::yes(&t["claimed_by"]) {
            return Source::Invalid;
        }
        if t["window"] == self.source_window {
            Source::Original
        } else if t.get("window").is_none() {
            Source::MissingWindow
        } else {
            Source::Invalid
        }
    }

    fn decide(&self, event: Event, p: &V, time: u64) -> App<Effect> {
        let age = time
            .checked_sub(self.checked)
            .ok_or("Invalid binding timestamp")?;
        transition(self.state, event, self.source(p), age)
    }

    fn validate(&mut self) -> App<()> {
        registry::key(&V::String(self.task.clone()))?;
        registry::key(&V::String(self.binding.project.clone()))?;
        if !id(&self.owner_session, "session:")
            || !id(&self.source_window, "window:")
            || self.binding.generation.len() != 32
            || !self
                .binding
                .generation
                .bytes()
                .all(|c| c.is_ascii_hexdigit())
        {
            return Err("Invalid owner binding".into());
        }
        self.tab.validate()?;
        let label = |s: &str| {
            !s.is_empty()
                && !s.starts_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        };
        if self.host.len() > 255
            || !self.host.split_once('@').map_or_else(
                || label(&self.host),
                |(user, host)| label(user) && label(host),
            )
        {
            return Err("Invalid Rex host label".into());
        }
        Ok(())
    }

    fn check(&self, transport: impl FnOnce(&str, &Tab) -> App<Reply>) -> App<Option<Status>> {
        match transport(&self.host, &self.tab)? {
            Reply::Closed { closed: true } => Ok(None),
            Reply::Closed { closed: false } => Err("Invalid probe response".into()),
            Reply::Live {
                session,
                window,
                blocks,
                status,
            } => {
                let mut seen = Tab {
                    session,
                    window,
                    blocks,
                };
                seen.validate()?;
                Ok((seen == self.tab).then_some(status))
            }
        }
    }
}

fn load(dir: &Path) -> App<Vec<Entry>> {
    match fs::read(dir.join(FILE)) {
        Ok(bytes) => {
            let mut rows: Vec<Entry> = serde_json::from_slice(&bytes)?;
            if rows.len() > 32 {
                return Err("Too many remote tabs".into());
            }
            let mut generations = std::collections::HashSet::new();
            let mut destinations = std::collections::HashSet::new();
            for row in &mut rows {
                row.validate()?;
                let coherent = match row.state {
                    State::Unbound => false,
                    State::Active(_) => row.status.is_some(),
                    State::Moving => row.status.is_none(),
                    State::Backoff { failures, .. } => {
                        row.status.is_none() && (1..LIMIT).contains(&failures)
                    }
                };
                if !coherent
                    || row.checked == 0
                    || row.checked > now() as u64
                    || !generations.insert(row.binding.generation.clone())
                    || !destinations.insert((row.host.clone(), row.tab.window.clone()))
                {
                    return Err("Invalid persisted remote binding".into());
                }
            }
            Ok(rows)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}

// Serialize only local cache replacements. Never take the project registry lock.
fn edit(dir: &Path, change: impl FnOnce(&mut Vec<Entry>) -> App<()>) -> App<()> {
    let _guard = lock(&dir.join("portable-tabs.lock"), true)?;
    let mut entries = load(dir)?;
    change(&mut entries)?;
    atomic(&dir.join(FILE), serde_json::to_vec(&entries)?)
}

// Observe outside locks. Compare the complete generation and state, then
// re-evaluate the source and deadline under the cache lock before publishing.
fn apply(
    dir: &Path,
    old: &Entry,
    event: Event,
    owner: impl Fn() -> App<V>,
    transport: impl FnOnce(&str, &Tab) -> App<Reply>,
    clock: impl Fn() -> u64,
) -> App<()> {
    let poll = matches!(event, Event::Check(Action::Poll, _));
    let result = match old.decide(event, &owner()?, clock())? {
        Effect::Keep => return Ok(()),
        Effect::Probe => {
            let Event::Check(action, Evidence::Request) = event else {
                return Err("Unexpected probe".into());
            };
            let evidence = match old.check(transport) {
                Ok(Some(status)) => Evidence::Live(status),
                Ok(None) => Evidence::Replaced,
                Err(_) => Evidence::Disconnected,
            };
            Event::Check(action, evidence)
        }
        Effect::Retire => event,
        Effect::Save(..) => return Err("Missing probe".into()),
    };
    edit(dir, |rows| {
        let index = rows
            .iter()
            .position(|e| e.host == old.host && e.tab.window == old.tab.window);
        if index.map(|i| &rows[i]) != (old.state != State::Unbound).then_some(old) {
            return if poll {
                Ok(())
            } else {
                Err("Stale remote binding".into())
            };
        }
        let time = clock();
        match old.decide(result, &owner()?, time)? {
            Effect::Save(state, status) => {
                let next = Entry {
                    state,
                    status,
                    checked: time,
                    ..old.clone()
                };
                if let Some(i) = index {
                    rows[i] = next;
                } else {
                    if rows.len() >= 32 {
                        return Err("Too many remote tabs".into());
                    }
                    rows.push(next);
                }
            }
            Effect::Retire => {
                if let Some(i) = index {
                    rows.remove(i);
                }
            }
            Effect::Keep => (),
            Effect::Probe => return Err("Incomplete probe".into()),
        }
        Ok(())
    })?;
    if !poll && matches!(result, Event::Check(_, Evidence::Replaced)) {
        return Err("Remote tab changed".into());
    }
    Ok(())
}

fn enroll(
    dir: &Path,
    mut entry: Entry,
    owner: impl Fn() -> App<V>,
    transport: impl FnOnce(&str, &Tab) -> App<Reply>,
) -> App<Binding> {
    entry.validate()?;
    if let Some(old) = load(dir)?
        .into_iter()
        .find(|e| e.host == entry.host && e.tab.window == entry.tab.window)
    {
        if old.binding.project != entry.binding.project
            || old.owner_session != entry.owner_session
            || old.task != entry.task
            || old.source_window != entry.source_window
            || old.tab != entry.tab
        {
            return Err("Conflicting enrollment".into());
        }
        entry = old;
    }
    apply(
        dir,
        &entry,
        Event::Check(Action::Enroll, Evidence::Request),
        owner,
        transport,
        || now() as u64,
    )?;
    Ok(entry.binding)
}

/// Call only after a reviewed remote restore passes its native verification.
/// The source task must still be registered. Failures never authorize a move.
pub fn enroll_verified(
    project: ProjectId<'_>,
    task: TaskId<'_>,
    source_window: &str,
    host: &str,
    session: &str,
    window: &str,
    blocks: &[String],
) -> App<Binding> {
    let owner = || -> App<V> { Ok(registry::current(&mut registry::data()?, project.0)?.take()) };
    let p = owner()?;
    let dir = registry::dir(&p)?;
    private(&dir)?;
    let binding = enroll(
        &dir,
        Entry {
            binding: Binding {
                project: project.0.into(),
                generation: token(16),
            },
            owner_session: field(&p, "sid")?.into(),
            task: task.0.into(),
            source_window: source_window.into(),
            host: host.into(),
            tab: Tab {
                session: session.into(),
                window: window.into(),
                blocks: blocks.to_vec(),
            },
            status: None,
            checked: 0,
            state: State::Unbound,
        },
        owner,
        probe,
    )?;
    daemon::start(&p, true)?;
    Ok(binding)
}

fn move_event(binding: &Binding, event: Event) -> App<()> {
    let owner =
        || -> App<V> { Ok(registry::current(&mut registry::data()?, &binding.project)?.take()) };
    let dir = registry::dir(&owner()?)?;
    let old = load(&dir)?
        .into_iter()
        .find(|e| &e.binding == binding)
        .ok_or("Stale remote binding")?;
    apply(&dir, &old, event, owner, probe, || now() as u64)
}

/// Record reviewed move intent before the caller independently verifies and closes the source.
/// This does not authorize closure.
pub fn begin_move(binding: &Binding) -> App<()> {
    move_event(binding, Event::Check(Action::Begin, Evidence::Request))
}

/// The caller must independently verify intentional source closure. Never infer
/// success from a missing window, a probe result or a cached observation.
pub fn finish_move(binding: &Binding, outcome: MoveOutcome) -> App<()> {
    move_event(
        binding,
        match outcome {
            MoveOutcome::VerifiedSourceClosed => Event::Check(Action::Confirm, Evidence::Request),
            MoveOutcome::Failed => Event::Failed,
        },
    )
}

fn refresh(
    dir: &Path,
    owner: impl Fn() -> App<V> + Sync,
    transport: impl Fn(&str, &Tab) -> App<Reply> + Sync,
    clock: impl Fn() -> u64 + Sync,
) -> App<bool> {
    let rows = load(dir)?;
    if rows.is_empty() {
        return Ok(false);
    }
    // The validated cache caps fan-out at 32. Publish each response immediately,
    // then join before another pass so a binding never has overlapping polls.
    let snapshot = owner()?;
    let event = Event::Check(Action::Poll, Evidence::Request);
    thread::scope(|scope| {
        let mut jobs = Vec::new();
        for old in &rows {
            if old.decide(event, &snapshot, clock())? != Effect::Keep {
                jobs.push(
                    thread::Builder::new().spawn_scoped(scope, || {
                        apply(dir, old, event, &owner, &transport, &clock)
                    })?,
                );
            }
        }
        for job in jobs {
            job.join().map_err(|_| "Remote probe panicked")??;
        }
        Ok(true)
    })
}

pub(crate) fn worker(pid: &str, dir: &Path) -> Option<mpsc::SyncSender<()>> {
    let (pid, dir) = (pid.to_owned(), dir.to_owned());
    spawn_worker(move || {
        refresh(
            &dir,
            || {
                let mut data = registry::data()?;
                if data[&pid]["id"] != pid {
                    return Ok(V::Null);
                }
                Ok(data[&pid].take())
            },
            probe,
            || now() as u64,
        )
    })
}

fn spawn_worker(pass: impl Fn() -> App<bool> + Send + 'static) -> Option<mpsc::SyncSender<()>> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("portable-tabs".into())
        .spawn(move || loop {
            let start = std::time::Instant::now();
            let wait = match pass() {
                Ok(false) => Duration::from_secs(60),
                Ok(true) => Duration::from_secs(5).saturating_sub(start.elapsed()),
                Err(_) => Duration::from_secs(5),
            };
            if matches!(
                rx.recv_timeout(wait),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ) {
                break;
            }
        })
        .ok()?;
    Some(tx)
}

/// Read only a recent successful observation for this owner and destination.
/// This hint cannot verify a transfer or grant permission to act.
pub fn status(
    project: ProjectId<'_>,
    task: TaskId<'_>,
    host: &str,
    window: &str,
) -> App<Option<Status>> {
    let mut data = registry::data()?;
    let p = registry::current(&mut data, project.0)?;
    Ok(observation(
        &load(&registry::dir(p)?)?,
        p,
        task,
        host,
        window,
        now() as u64,
    ))
}

fn observation(
    entries: &[Entry],
    p: &V,
    task: TaskId<'_>,
    host: &str,
    window: &str,
    time: u64,
) -> Option<Status> {
    entries
        .iter()
        .find(|e| {
            e.task == task.0
                && e.host == host
                && e.tab.window == window
                && match e.state {
                    State::Active(Mode::Duplicate) => e.source(p) == Source::Original,
                    State::Active(Mode::Moved) => e.source(p) != Source::Invalid,
                    State::Unbound | State::Moving | State::Backoff { .. } => false,
                }
                && time
                    .checked_sub(e.checked)
                    .is_some_and(|age| age < PERIOD * 2)
        })
        .and_then(|e| e.status)
}

#[cfg(test)]
mod tests;
