//! Owner-only enrollment. The daemon polls a read-only projection, independently
//! of the review queue. Neither the remote script nor the cache owns a task.
use crate::{daemon, registry, support::*, ProjectId, TaskId, V};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path, process::Command, sync::mpsc, thread, time::Duration};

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

impl Tab {
    fn validate(&mut self) -> App<()> {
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
    generation: String,
    owner_session: String,
    task: String,
    source_window: String,
    host: String,
    tab: Tab,
    status: Option<Status>,
    checked: u64,
    failures: u8,
}

impl Entry {
    fn owns(&self, p: &V) -> bool {
        p["sid"] == self.owner_session
            && crate::list(&p["tasks"]).iter().any(|t| {
                t["id"] == self.task
                    && t["window"] == self.source_window
                    && !crate::yes(&t["finished"])
                    && !crate::yes(&t["claimed_by"])
            })
    }

    fn check(&mut self, transport: impl FnOnce(&str, &Tab) -> App<Reply>) -> App<Option<Status>> {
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
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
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

fn enroll(
    dir: &Path,
    mut entry: Entry,
    owner: impl Fn() -> App<V>,
    transport: impl FnOnce(&str, &Tab) -> App<Reply>,
) -> App<()> {
    if registry::key(&V::String(entry.task.clone())).is_err()
        || entry.source_window.is_empty()
        || entry.owner_session.is_empty()
        || !entry.owns(&owner()?)
    {
        return Err("Source task changed".into());
    }
    entry.status = Some(entry.check(transport)?.ok_or("Remote tab changed")?);
    entry.checked = now() as u64;
    edit(dir, |rows| {
        if !entry.owns(&owner()?) {
            return Err("Source task changed".into());
        }
        if let Some(old) = rows
            .iter_mut()
            .find(|e| e.host == entry.host && e.tab.window == entry.tab.window)
        {
            if old.task != entry.task || old.tab != entry.tab {
                return Err("Conflicting enrollment".into());
            }
            *old = entry;
        } else {
            if rows.len() >= 32 {
                return Err("Too many remote tabs".into());
            }
            rows.push(entry);
        }
        Ok(())
    })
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
) -> App<()> {
    let owner = || -> App<V> { Ok(registry::current(&mut registry::data()?, project.0)?.take()) };
    let p = owner()?;
    let dir = registry::dir(&p)?;
    private(&dir)?;
    enroll(
        &dir,
        Entry {
            generation: token(16),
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
            failures: 0,
        },
        owner,
        probe,
    )?;
    daemon::start(&p, true)
}

fn refresh(
    dir: &Path,
    owner: impl Fn() -> App<V>,
    transport: impl Fn(&str, &Tab) -> App<Reply>,
    clock: impl Fn() -> u64,
) -> App<bool> {
    let rows = load(dir)?;
    for old in &rows {
        let time = clock();
        if time >= old.checked && time - old.checked < PERIOD << old.failures.min(LIMIT) {
            continue;
        }
        let mut next = old.clone();
        let mut keep = old.owns(&owner()?);
        if keep {
            match next.check(&transport) {
                Ok(Some(status)) => {
                    next.status = Some(status);
                    next.failures = 0;
                }
                Ok(None) => keep = false,
                Err(_) => {
                    next.status = None;
                    next.failures = next.failures.saturating_add(1);
                    keep = next.failures < LIMIT;
                }
            }
            next.checked = clock();
        }
        edit(dir, |current| {
            // A fresh enrollment while the request was in flight always wins.
            if let Some(i) = current.iter().position(|e| e == old) {
                if keep && next.owns(&owner()?) {
                    current[i] = next;
                } else {
                    current.remove(i);
                }
            }
            Ok(())
        })?;
    }
    Ok(!rows.is_empty())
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
            let wait = if matches!(pass(), Ok(true)) { 5 } else { 60 };
            if matches!(
                rx.recv_timeout(Duration::from_secs(wait)),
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
                && e.owns(p)
                && e.failures == 0
                && time
                    .checked_sub(e.checked)
                    .is_some_and(|age| age < PERIOD * 2)
        })
        .and_then(|e| e.status)
}

#[cfg(test)]
mod tests;
