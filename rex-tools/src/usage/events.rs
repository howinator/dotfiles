//! Capture only static bindings, surfaces and allowlisted lifecycle changes.
mod store;
mod writer;
use super::{Binding, Surface};
use crate::support::App;
use std::cell::{Cell, RefCell};
use std::sync::{atomic::AtomicI64, Arc};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
pub(super) use store::{control, Control};
pub use writer::background;
pub(super) use writer::deferred;
use writer::emit;

thread_local! {
    static ACTIVE: RefCell<Option<Menu>> = const { RefCell::new(None) };
    static PARENT: Cell<Option<Dispatch>> = const { Cell::new(None) };
}

fn now_ns() -> i64 {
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

struct Restore(Option<Dispatch>);

impl Drop for Restore {
    fn drop(&mut self) {
        PARENT.set(self.0);
    }
}

pub(super) fn dispatch<T>(binding: Binding, run: impl FnOnce() -> App<T>) -> App<T> {
    let current = Dispatch {
        binding,
        started: now_ns(),
    };
    let parent = Restore(PARENT.replace(Some(current)));
    let result = run();
    if result.is_ok() {
        emit(Event::Action(current, parent.0));
    }
    result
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
        view
    }

    fn open(&mut self, surface: Surface, picker: Option<Binding>, from: Option<(Surface, i64)>) {
        let opened = now_ns();
        let menu = Menu {
            surface,
            // Repository menus inherit a shortcut that may predate the
            // picker itself (for example while listing remote checkouts).
            picker: picker.map(|binding| Dispatch {
                binding,
                started: PARENT.get().map_or(opened, |d| d.started),
            }),
            from: from
                .or_else(|| ACTIVE.with_borrow(|view| view.as_ref().map(|m| (m.surface, m.opened))))
                .or_else(|| PARENT.get().map(|d| (d.binding.surface, d.started))),
            started: Instant::now(),
            opened,
            row: Arc::default(),
        };
        emit(Event::Open(menu.clone()));
        self.parent = ACTIVE.replace(Some(menu.clone()));
        self.current = Some(menu);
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

enum Event {
    Action(Dispatch, Option<Dispatch>),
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
