//! Apply recording boundaries and append each batch in one SQLite transaction.
use super::{now_ns, Event, Record};
use crate::support::{self, App};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::json;
use std::sync::atomic::Ordering;
use std::time::Duration;

impl Record {
    fn insert(&self, tx: &rusqlite::Transaction<'_>, cutoff: i64) -> App<()> {
        if self.at < cutoff {
            return Ok(());
        }
        let (kind, mut properties) = match &self.event {
            Event::Action(action, parent) => {
                if action.started < cutoff {
                    return Ok(());
                }
                let b = action.binding;
                let mut data = json!({"surface": b.surface, "action": b.action.definition().0, "binding": b.key});
                if let Some(origin) = parent.filter(|p| p.started >= cutoff) {
                    let p = origin.binding;
                    data["from"] = json!(p.surface);
                    data["via"] = json!(p.key);
                }
                ("action", data)
            }
            Event::Open(menu) => {
                if menu.opened < cutoff {
                    return Ok(());
                }
                let from = menu
                    .from
                    .filter(|(_, started)| *started >= cutoff)
                    .map(|(surface, _)| surface);
                let mut data = json!({"menu": menu.surface, "from": from});
                if let Some(picker) = menu.picker {
                    if picker.started < cutoff && picker.binding.surface != super::Surface::Picker {
                        return Ok(());
                    }
                    let b = picker.binding;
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
                if let Some(picker) = menu.picker {
                    data["menu"] = json!(picker.binding.action.definition().0);
                }
                ("menu.close", data)
            }
            Event::State(name) => ("rex.state", json!({"change":name.name()})),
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

pub(super) fn append(db: &mut Option<Connection>, records: &[Record]) -> App<()> {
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

pub(in crate::usage) enum Control {
    Status,
    Clear,
    Pause(bool),
}

pub(in crate::usage) fn control(command: Control) -> App<()> {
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
