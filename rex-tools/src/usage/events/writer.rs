//! Bounded interactive delivery and contention handoff for Lua callbacks.
use super::{now_ns, store::append, Event, Record, Surface, ACTIVE};
use crate::support::{self, App};
use std::cell::{Cell, RefCell};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{atomic::Ordering, mpsc};
use std::thread;
use std::time::Duration;

thread_local! {
    static DEFERRED: Cell<Option<i64>> = const { Cell::new(None) };
    static WRITER: RefCell<Option<Writer>> = const { RefCell::new(None) };
}

impl Record {
    pub(super) fn callback(&self) -> bool {
        DEFERRED.get().is_none()
            && match self.event {
                Event::State(_) => true,
                Event::Action(d, ..) => {
                    d.binding.surface == Surface::Lua
                        || (d.binding.surface == Surface::Overview && d.binding.key == "esc")
                }
                _ => false,
            }
    }
}

// UI threads never wait for a database lock. Keep one bounded queue per
// interactive loop and drain it on normal exit, including cancellation.
struct Writer {
    sender: mpsc::SyncSender<Record>,
    finished: mpsc::Receiver<()>,
}

pub struct Drain(Duration);

pub fn background(detached_close: bool) -> Drain {
    let (sender, receiver) = mpsc::sync_channel(512);
    let (done, finished) = mpsc::channel();
    // Keep the disconnected queue on spawn failure. Never fall back to
    // synchronous SQLite on the UI thread.
    let _ = thread::Builder::new()
        .name("rex-usage".into())
        .spawn(move || {
            let mut db = None;
            while let Ok(first) = receiver.recv() {
                let mut batch = vec![first];
                batch.extend(receiver.try_iter());
                if append(&mut db, &batch).is_err() {
                    // A rolled-back row number can be reused by another writer.
                    let count = batch.len();
                    for record in batch {
                        if let Event::Open(menu) = record.event {
                            menu.row.store(0, Ordering::Relaxed);
                        }
                    }
                    db = None;
                    gap(Some(count));
                }
            }
            let _ = done.send(());
        });
    WRITER.set(Some(Writer { sender, finished }));
    Drain(Duration::from_millis(if detached_close { 80 } else { 500 }))
}

pub(super) fn flush(timeout: Duration) {
    if let Some(writer) = WRITER.take() {
        drop(writer.sender);
        if writer.finished.recv_timeout(timeout).is_err() {
            gap(None)
        }
    }
}

impl Drop for Drain {
    fn drop(&mut self) {
        flush(self.0);
    }
}

// A Rex Lua callback waits for its helper. If another writer owns SQLite,
// hand off only the validated receipt, never the command that produced it.
// Preserve the original timestamp across a concurrent disable or clear.
pub(in crate::usage) fn deferred(stamp: i64, args: &[String]) -> App<()> {
    if !matches!(args.first().map(String::as_str), Some("_lua" | "_state"))
        || !(0..=now_ns()).contains(&stamp)
    {
        return Err("Invalid deferred usage receipt".into());
    }
    DEFERRED.set(Some(stamp));
    let result = super::super::run(args);
    DEFERRED.set(None);
    result
}

fn defer(item: &Record) -> App<()> {
    let mut child = Command::new(std::env::current_exe()?);
    child.args(["usage", "_pending", &item.at.to_string()]);
    match item.event {
        Event::Action(d, _, outcome, source) => child.args([
            "_lua",
            d.binding.action.definition().0,
            d.binding.key,
            &d.started.to_string(),
            serde_json::to_value(outcome)?.as_str().unwrap(),
            source,
        ]),
        Event::State(change) => child.args(["_state", change.name()]),
        Event::Open(_) | Event::Close(..) => return Err("Not a Lua receipt".into()),
    };
    child
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    Ok(())
}

pub(super) type Queue = Option<mpsc::SyncSender<Record>>;

pub(super) fn queue() -> Queue {
    WRITER.with_borrow(|writer| writer.as_ref().map(|w| w.sender.clone()))
}

pub(super) fn emit(event: Event) {
    send(queue(), event, ACTIVE.with_borrow(Clone::clone));
}

pub(super) fn send(queue: Queue, event: Event, context: Option<super::Menu>) {
    if std::env::var_os("HOME").is_none() {
        return;
    }
    let item = Record {
        at: DEFERRED.get().unwrap_or_else(now_ns),
        context,
        event,
    };
    if let Some(sender) = queue {
        if sender.try_send(item).is_err() {
            gap(Some(1));
        }
    } else if let Err(error) = append(&mut None, std::slice::from_ref(&item)) {
        if item.callback()
            && error
                .downcast_ref::<rusqlite::Error>()
                .is_some_and(|e| e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy))
            && defer(&item).is_ok()
        {
            return;
        }
        if let Event::Open(menu) = &item.event {
            menu.row.store(0, Ordering::Relaxed);
        }
        gap(Some(1));
    }
}

fn gap(count: Option<usize>) {
    // No details or input on failure. Do not retry the user's action.
    let dir = support::state("rex-usage");
    if support::private(&dir).is_ok() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("incomplete"))
        {
            let count = count.map_or_else(|| "unknown".to_owned(), |n| n.to_string());
            // The legacy marker is a single byte without a final newline.
            // Append the separator and record together for concurrent writers.
            let separator = if f.metadata().is_ok_and(|m| m.len() == 1) {
                "\n"
            } else {
                ""
            };
            let record = format!("{separator}{} {count}\n", now_ns() / 1_000_000);
            let _ = f.write_all(record.as_bytes());
        }
    }
}
