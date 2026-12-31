//! The only persistence boundary. Event data comes from static bindings and
//! surface enums, never the terminal event, selected row, or command arguments.
use super::{Binding, Surface};
use crate::support::{self, App};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicI64, Ordering},
    mpsc, Arc,
};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

thread_local! {
    static DEFERRED: Cell<Option<i64>> = const { Cell::new(None) };
    static ACTIVE: RefCell<Option<Menu>> = const { RefCell::new(None) };
    static PARENT: Cell<Option<Binding>> = const { Cell::new(None) };
    static WRITER: RefCell<Option<Writer>> = const { RefCell::new(None) };
}

fn now_ns() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as i64
}

pub(super) fn dispatch<T>(binding: Binding, run: impl FnOnce() -> App<T>) -> App<T> {
    let parent = PARENT.replace(Some(binding));
    let result = run();
    PARENT.set(parent);
    if result.is_ok() {
        emit(Event::Action(binding, parent));
    }
    result
}

#[derive(Clone)]
struct Menu {
    surface: Surface,
    picker: Option<Binding>,
    from: Option<Surface>,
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
        let from = self.current.as_ref().map(|m| m.surface);
        self.close();
        self.open(surface, None, from);
    }

    pub fn picker(binding: Binding) -> Self {
        let mut view = Self::default();
        view.open(Surface::Picker, Some(binding), None);
        view
    }

    fn open(&mut self, surface: Surface, picker: Option<Binding>, from: Option<Surface>) {
        let menu = Menu {
            surface,
            picker,
            from: from
                .or_else(|| ACTIVE.with_borrow(|view| view.as_ref().map(|m| m.surface)))
                .or_else(|| PARENT.get().map(|b| b.surface)),
            started: Instant::now(),
            opened: now_ns(),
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

enum Event {
    Action(Binding, Option<Binding>),
    Open(Menu),
    Close(Menu, u64),
    State(&'static str),
}

pub(super) fn state(name: &'static str) {
    emit(Event::State(name));
}

struct Record {
    at: i64,
    event: Event,
    context: Option<Menu>,
}

impl Record {
    fn callback(&self) -> bool {
        DEFERRED.get().is_none()
            && matches!(
                self.event,
                Event::State(_)
                    | Event::Action(
                        Binding {
                            surface: Surface::Lua,
                            ..
                        },
                        _
                    )
            )
    }

    fn insert(&self, tx: &rusqlite::Transaction<'_>, cutoff: i64) -> App<()> {
        if self.at < cutoff {
            return Ok(());
        }
        let (kind, mut properties) = match &self.event {
            Event::Action(b, parent) => {
                let mut data = json!({"surface": b.surface, "action": b.action.definition().0, "binding": b.key});
                if let Some(p) = parent {
                    data["from"] = json!(p.surface);
                    data["via"] = json!(p.key);
                }
                ("action", data)
            }
            Event::Open(menu) => {
                let mut data = json!({"menu": menu.surface, "from": menu.from});
                if let Some(b) = menu.picker {
                    data["menu"] = json!(b.action.definition().0);
                    data["surface"] = json!(b.surface);
                    data["binding"] = json!(b.key);
                }
                ("menu.open", data)
            }
            Event::Close(menu, duration) => {
                let open = menu.row.load(Ordering::Relaxed);
                if menu.opened < cutoff || open == 0 {
                    return Ok(());
                }
                let mut data = json!({"menu":menu.surface, "open_id":open, "duration_ms":duration});
                if let Some(b) = menu.picker {
                    data["menu"] = json!(b.action.definition().0);
                }
                ("menu.close", data)
            }
            Event::State(name) => ("rex.state", json!({"change":name})),
        };
        if let Some(context) = &self.context {
            let row = context.row.load(Ordering::Relaxed);
            if context.opened >= cutoff && row != 0 {
                match self.event {
                    Event::Action(..) => properties["open_id"] = json!(row),
                    Event::Open(_) => properties["parent_open_id"] = json!(row),
                    Event::Close(..) | Event::State(_) => (),
                }
            }
        }
        properties["v"] = json!(1);
        tx.execute(
            "INSERT INTO events(timestamp_ms,event,properties) VALUES (?1,?2,?3)",
            rusqlite::params![self.at / 1_000_000, kind, properties.to_string()],
        )?;
        if let Event::Open(menu) = &self.event {
            menu.row.store(tx.last_insert_rowid(), Ordering::Relaxed);
        }
        Ok(())
    }
}

// UI threads never wait for a database lock. Keep one bounded queue per
// interactive loop and drain it on normal exit, including cancellation.
struct Writer {
    sender: mpsc::SyncSender<Record>,
    worker: thread::JoinHandle<()>,
}

pub struct Drain;

pub fn background() -> Drain {
    let (sender, receiver) = mpsc::sync_channel(512);
    if let Ok(worker) = thread::Builder::new()
        .name("rex-usage".into())
        .spawn(move || {
            let mut db = None;
            while let Ok(first) = receiver.recv() {
                let mut batch = vec![first];
                batch.extend(receiver.try_iter());
                if append(&mut db, &batch).is_err() {
                    // A rolled-back row number can be reused by another writer.
                    for record in batch {
                        if let Event::Open(menu) = record.event {
                            menu.row.store(0, Ordering::Relaxed);
                        }
                    }
                    db = None;
                    gap();
                }
            }
        })
    {
        WRITER.set(Some(Writer { sender, worker }));
    }
    Drain
}

impl Drop for Drain {
    fn drop(&mut self) {
        if let Some(writer) = WRITER.take() {
            drop(writer.sender);
            if writer.worker.join().is_err() {
                gap();
            }
        }
    }
}

// A Rex Lua callback waits for its helper. If another writer owns SQLite,
// hand off only the validated receipt, never the command that produced it.
// Preserve the original timestamp across a concurrent disable or clear.
pub(super) fn deferred(stamp: i64, args: &[String]) -> App<()> {
    if !matches!(args.first().map(String::as_str), Some("_lua" | "_state"))
        || !(0..=now_ns()).contains(&stamp)
    {
        return Err("Invalid deferred usage receipt".into());
    }
    DEFERRED.set(Some(stamp));
    let result = super::run(args);
    DEFERRED.set(None);
    result
}

fn defer(item: &Record) -> App<()> {
    let mut child = Command::new(std::env::current_exe()?);
    child.args(["usage", "_pending", &item.at.to_string()]);
    match item.event {
        Event::Action(b, _) => child.args(["_lua", b.action.definition().0, b.key]),
        Event::State(change) => child.args(["_state", change]),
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

fn emit(event: Event) {
    if std::env::var_os("HOME").is_none() {
        return;
    }
    let item = Record {
        at: DEFERRED.get().unwrap_or_else(now_ns),
        context: ACTIVE.with_borrow(Clone::clone),
        event,
    };
    WRITER.with_borrow(|writer| {
        if let Some(writer) = writer {
            if writer.sender.try_send(item).is_err() {
                gap();
            }
        } else if let Err(error) = append(&mut None, std::slice::from_ref(&item)) {
            if item.callback()
                && error.downcast_ref::<rusqlite::Error>().is_some_and(|e| {
                    e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                })
                && defer(&item).is_ok()
            {
                return;
            }
            if let Event::Open(menu) = &item.event {
                menu.row.store(0, Ordering::Relaxed);
            }
            gap();
        }
    })
}

fn gap() {
    // No details or input on failure. Do not retry the user's action.
    let _ = std::fs::write(support::state("rex-usage").join("incomplete"), b"1");
}

fn connect(callback: bool) -> App<Connection> {
    let dir = support::state("rex-usage");
    support::private(&dir)?;
    let db = Connection::open(dir.join("counts.sqlite"))?;
    db.busy_timeout(if callback {
        Duration::ZERO
    } else {
        Duration::from_secs(2)
    })?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS events(
        id INTEGER PRIMARY KEY, timestamp_ms INTEGER NOT NULL,
        event TEXT NOT NULL, properties TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(properties)));
        CREATE TABLE IF NOT EXISTS recording(
        id INTEGER PRIMARY KEY CHECK(id=1), paused INTEGER NOT NULL, cutoff_ns INTEGER NOT NULL);",
    )?;
    if !db.prepare("SELECT 1 FROM recording")?.exists([])? {
        // Preserve the previous recorder's pause setting, never invent events
        // from totals. Old data stays untouched until explicit clear.
        let paused = db.table_exists(None, "period")?
            && db
                .prepare("SELECT 1 FROM period WHERE paused IS NOT NULL")?
                .exists([])?;
        db.execute("INSERT OR IGNORE INTO recording VALUES(1,?1,0)", [paused])?;
    }
    Ok(db)
}

fn append(db: &mut Option<Connection>, records: &[Record]) -> App<()> {
    if db.is_none() {
        *db = Some(connect(records[0].callback())?);
    }
    let tx = db
        .as_mut()
        .unwrap()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (paused, cutoff): (bool, i64) = tx.query_row(
        "SELECT paused,cutoff_ns FROM recording WHERE id=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if !paused {
        for record in records {
            record.insert(&tx, cutoff)?;
        }
    }
    tx.commit()?;
    Ok(())
}

pub(super) enum Control {
    Status,
    Clear,
    Pause(bool),
}

pub(super) fn control(command: Control) -> App<()> {
    let mut db = connect(false)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let marker = support::state("rex-usage").join("incomplete");
    match command {
        Control::Status => {
            let paused: bool = tx.query_row("SELECT paused FROM recording", [], |r| r.get(0))?;
            println!(
                "Tracking {} · ~/.local/state/rex-usage/counts.sqlite · events",
                if paused { "disabled" } else { "enabled" }
            );
            if marker.exists() {
                println!("Incomplete collection since last clear. Check storage and contention.");
            }
        }
        Control::Pause(paused) => {
            tx.execute(
                "UPDATE recording SET paused=?1,cutoff_ns=?2 WHERE paused<>?1",
                rusqlite::params![paused, now_ns()],
            )?;
            if tx.table_exists(None, "period")? {
                if paused {
                    tx.execute(
                        "UPDATE period SET paused=unixepoch() WHERE paused IS NULL",
                        [],
                    )?;
                } else {
                    tx.execute("UPDATE period SET excluded=excluded+max(0,unixepoch()-paused),paused=NULL WHERE paused IS NOT NULL", [])?;
                }
            }
        }
        Control::Clear => {
            tx.execute_batch("PRAGMA secure_delete=ON; DELETE FROM events;")?;
            if tx.table_exists(None, "counts")? {
                tx.execute("DELETE FROM counts", [])?;
            }
            if tx.table_exists(None, "period")? {
                tx.execute_batch(
                    "UPDATE period SET start=unixepoch(),excluded=0,
                paused=CASE WHEN paused IS NOT NULL THEN unixepoch() END;",
                )?;
            }
            tx.execute("UPDATE recording SET cutoff_ns=?1", [now_ns()])?;
        }
    }
    tx.commit()?;
    if matches!(command, Control::Clear) {
        let _ = std::fs::remove_file(marker);
    }
    Ok(())
}
