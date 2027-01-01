//! Capture only static bindings, surfaces and allowlisted lifecycle changes.
mod store;
mod writer;
use super::{Binding, Surface};
use crate::support::App;
use std::cell::RefCell;
use std::sync::{atomic::AtomicI64, Arc};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
pub(super) use store::{control, Control};
pub use writer::background;
pub(super) use writer::deferred;
use writer::emit;

thread_local! {
    static PENDING: RefCell<Option<Receipt>> = const {RefCell::new(None)};
    static ACTIVE: RefCell<Option<Menu>> = const { RefCell::new(None) };
    static CURRENT: RefCell<Option<Frame>> = const { RefCell::new(None) };
}

pub(super) fn now_ns() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as i64
}

#[derive(Clone, Copy)]
struct Dispatch {
    binding: Binding,
    started: i64,
}

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Success,
    Failed,
    Rejected,
    Cancelled,
    Unknown,
}

fn actor(hint: &'static str) -> &'static str {
    use std::env::{var, var_os};
    match var("REX_USAGE_ACTOR").as_deref() {
        Ok("agent") => "agent",
        Ok("human") => "human",
        Ok("automation") => "automation",
        Ok(_) => "unknown",
        Err(_)
            if [
                "CODEX_THREAD_ID",
                "CODEX_SESSION_ID",
                "CLAUDECODE",
                "CODEX_CI",
            ]
            .iter()
            .any(|v| var_os(v).is_some()) =>
        {
            "agent"
        }
        Err(_) if var_os("CI").is_some() => "automation",
        Err(_) => hint,
    }
}

pub(super) fn lua(binding: Binding, started: i64, extra: &[&str]) -> App<()> {
    use Outcome::*;
    let (outcome, hint) = match extra {
        [] => (Unknown, "unknown"),
        [result, source] => (
            match *result {
                "failed" => Failed,
                "unknown" => Unknown,
                "rejected" => Rejected,
                _ => return Err("Invalid receipt".into()),
            },
            match *source {
                "human" => "human",
                "unknown" => "unknown",
                "automation" => "automation",
                "agent" => "agent",
                _ => return Err("Invalid source".into()),
            },
        ),
        _ => return Err("Invalid receipt".into()),
    };
    if matches!(binding.action.definition().1, super::Exempt(_)) {
        return Err("Exempt binding".into());
    }
    emit(Event::Action(
        Dispatch { binding, started },
        None,
        outcome,
        actor(hint),
    ));
    Ok(())
}

pub(super) fn reject(binding: Binding) {
    if !matches!(binding.action.definition().1, super::Exempt(_)) {
        emit(Event::Action(
            Dispatch {
                binding,
                started: now_ns(),
            },
            current(),
            Outcome::Rejected,
            actor(input_hint()),
        ));
    }
}

struct Frame {
    action: Dispatch,
    origin: Option<Menu>,
}

fn current() -> Option<Dispatch> {
    CURRENT.with_borrow(|frame| frame.as_ref().map(|f| f.action))
}

struct Restore(Option<Frame>);

impl Drop for Restore {
    fn drop(&mut self) {
        CURRENT.set(self.0.take());
    }
}

pub(super) struct Receipt {
    frame: Frame,
    parent: Option<Dispatch>,
    queue: writer::Queue,
    actor: &'static str,
}

// Keep the visit itself, not its current row number. The writer may still
// have the open queued when the action completes on a different thread.
pub(super) fn capture(binding: Binding, started: i64) -> Receipt {
    if let Some(receipt) =
        PENDING.with_borrow_mut(|slot| slot.take_if(|r| r.frame.action.binding == binding))
    {
        return receipt;
    }
    Receipt {
        frame: Frame {
            action: Dispatch { binding, started },
            origin: ACTIVE.with_borrow(Clone::clone),
        },
        parent: current(),
        queue: writer::queue(),
        actor: actor(input_hint()),
    }
}

// Transfer ownership at prepare(), preserving start, origin and actor.
// A failed preflight has no worker and must still be counted once.
pub fn preflight<T>(binding: Binding, run: impl FnOnce() -> App<T>) -> App<T> {
    if matches!(binding.action.definition().1, super::Exempt(_)) {
        return run();
    }
    let previous = PENDING.replace(Some(capture(binding, now_ns())));
    let result = run();
    if let Some(r) = PENDING.replace(previous) {
        let outcome = if result.is_err() {
            Outcome::Rejected
        } else {
            Outcome::Cancelled
        };
        writer::send(
            r.queue,
            Event::Action(r.frame.action, r.parent, outcome, r.actor),
            r.frame.origin,
        );
    }
    result
}

impl Receipt {
    pub(super) fn run<T>(self, run: impl FnOnce() -> App<T>) -> App<T> {
        let _restore = Restore(CURRENT.replace(Some(self.frame)));
        let result = run();
        if let Some(frame) = CURRENT.take() {
            let outcome = match &result {
                Ok(_) => Outcome::Success,
                Err(e) if e.is::<crate::terminal::Rejected>() => Outcome::Rejected,
                Err(e) if e.to_string() == crate::terminal::CANCELLED => Outcome::Cancelled,
                Err(_) => Outcome::Failed,
            };
            writer::send(
                self.queue,
                Event::Action(frame.action, self.parent, outcome, self.actor),
                frame.origin,
            );
        }
        result
    }
}

#[derive(Clone)]
struct Menu {
    surface: Surface,
    picker: Option<Dispatch>,
    from: Option<(Surface, i64)>,
    started: Instant,
    opened: i64,
    // The row number only links this open to its close. No persistent UI ID.
    row: Arc<AtomicI64>,
    live: Arc<std::sync::OnceLock<Lease>>,
}

struct Lease(std::path::PathBuf, std::fs::File);
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = self.1.unlock();
    }
}

#[derive(Default)]
pub struct View {
    current: Option<Menu>,
    parent: Option<Menu>,
}

impl View {
    /// Called after drawing a view. Repaints don't start another visit.
    pub fn show(&mut self, surface: Surface) {
        if self.current.as_ref().is_some_and(|m| m.surface == surface) {
            return;
        }
        let from = self.current.as_ref().map(|m| (m.surface, m.opened));
        self.close();
        self.open(surface, None, from);
    }

    pub fn picker(binding: Binding) -> Self {
        let mut view = Self::default();
        view.open(Surface::Picker, Some(binding), None);
        // Only a WithMenu operation owns its picker. Ordinary selection
        // dispatches start inside the picker and already capture it.
        CURRENT.with_borrow_mut(|frame| {
            if let Some(f) = frame {
                if f.action.binding.menu() == Some(binding) {
                    f.origin = view.current.clone();
                }
            }
        });
        view
    }

    fn open(&mut self, surface: Surface, picker: Option<Binding>, from: Option<(Surface, i64)>) {
        if !surface.records_visits() {
            return;
        }
        let opened = now_ns();
        let menu = Menu {
            surface,
            // Repository menus inherit a shortcut that may predate the
            // picker itself (for example while listing remote checkouts).
            picker: picker.map(|binding| Dispatch {
                binding,
                started: current().map_or(opened, |d| d.started),
            }),
            from: from
                .or_else(|| ACTIVE.with_borrow(|view| view.as_ref().map(|m| (m.surface, m.opened))))
                .or_else(|| current().map(|d| (d.binding.surface, d.started))),
            started: Instant::now(),
            opened,
            row: Arc::default(),
            live: Arc::default(),
        };
        emit(Event::Open(menu.clone()));
        self.parent = ACTIVE.replace(Some(menu.clone()));
        self.current = Some(menu);
    }

    // End the visit while its owner is alive. Flush before the detached
    // worker can destroy the tab, even if the parent never runs again.
    pub fn handoff(&mut self, child: &mut std::process::Command) {
        let menu = self.current.clone();
        self.close();
        // The detached worker has its own lock timeout. Do not stack two
        // long waits on the close path when the database is locked.
        writer::flush(std::time::Duration::from_millis(80));
        child
            .env_remove("REX_USAGE_CLOSE")
            .env("REX_USAGE_ACTOR", actor(input_hint()));
        if let Some(menu) = menu {
            let row = menu.row.load(std::sync::atomic::Ordering::Acquire);
            // A timed-out writer may still commit before the worker records its action.
            child.env("REX_USAGE_CLOSE", format!("{}:{}", row, menu.opened));
        }
    }

    fn close(&mut self) {
        if let Some(menu) = self.current.take() {
            ACTIVE.set(self.parent.take());
            let duration = menu.started.elapsed().as_millis() as u64;
            emit(Event::Close(menu, duration));
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Clone, Copy)]
enum LifecycleChange {
    SessionCreated,
    SessionDestroyed,
    BlockClosed,
}

impl LifecycleChange {
    fn name(self) -> &'static str {
        match self {
            Self::SessionCreated => "session_created",
            Self::SessionDestroyed => "session_destroyed",
            Self::BlockClosed => "block_closed",
        }
    }
}

fn input_hint() -> &'static str {
    if crate::terminal::stdin_is_terminal() {
        "human"
    } else {
        "unknown"
    }
}

enum Event {
    Action(Dispatch, Option<Dispatch>, Outcome, &'static str),
    Open(Menu),
    Close(Menu, u64),
    State(LifecycleChange),
}

pub(super) fn state(name: &str) -> App<()> {
    use LifecycleChange::*;
    let change = [SessionCreated, SessionDestroyed, BlockClosed]
        .into_iter()
        .find(|c| c.name() == name)
        .ok_or("Unknown state event")?;
    emit(Event::State(change));
    Ok(())
}

struct Record {
    at: i64,
    event: Event,
    context: Option<Menu>,
}
