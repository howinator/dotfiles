//! Combine a consistent snapshot with the same catalog used for dispatch.
use super::{inventory, Action, Binding, Policy, Surface};
use crate::support::App;
use rusqlite::Transaction;
use std::collections::BTreeMap;
use std::io::{self, Write};

const WEEK: i64 = 7 * 86400;

pub(super) struct Snapshot {
    start: String,
    end: String,
    paused: bool,
    seconds: i64,
    counts: BTreeMap<String, (i64, String)>,
}

impl Snapshot {
    pub(super) fn read(tx: &Transaction<'_>) -> App<Self> {
        let (start, end, paused, seconds) = tx.query_row(
            "SELECT datetime(start,'unixepoch'),datetime(coalesce(paused,unixepoch()),'unixepoch'),
                    paused IS NOT NULL,max(0,coalesce(paused,unixepoch())-start-excluded)
             FROM period",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let mut q = tx.prepare("SELECT action,n,datetime(last,'unixepoch') FROM counts")?;
        let counts = q
            .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self {
            start,
            end,
            paused,
            seconds,
            counts,
        })
    }

    fn suggestions(&self, out: &mut impl Write) -> io::Result<()> {
        writeln!(out, "Manual review only · no controls changed")?;
        if self.seconds < 4 * WEEK {
            return writeln!(
                out,
                "Collect four enabled weeks before reviewing shortcuts."
            );
        }
        let uses = |b: Binding| self.counts.get(&b.counter()).map_or(0, |v| v.0);
        // Only compare interchangeable paths to the same catalog action.
        let sessions = || inventory().filter(|b| b.surface == Surface::Sessions);
        for action in [
            Action::Pulls,
            Action::Diff,
            Action::Followup,
            Action::Refresh,
            Action::Visibility,
        ] {
            let mut aliases = sessions().filter(|b| b.action == action);
            if let (Some(a), Some(b)) = (aliases.next(), aliases.next()) {
                let (rare, common) = if uses(a) < uses(b) { (a, b) } else { (b, a) };
                if uses(common) >= 10 && uses(rare) <= 1 {
                    let proposal = if uses(rare) == 0 {
                        "Remove"
                    } else {
                        "Simplify"
                    };
                    writeln!(
                        out,
                        "{proposal} {}? {} uses vs {} for {}. Check search-mode access first.",
                        rare.counter(),
                        uses(rare),
                        uses(common),
                        common.counter()
                    )?;
                }
            }
        }
        for (surface, opener) in [
            (Surface::Preview, Action::Preview),
            (Surface::Prs, Action::ProjectPrs),
        ] {
            let opens: i64 = inventory().filter(|b| b.action == opener).map(uses).sum();
            if opens >= 10 {
                for b in inventory().filter(|b| b.surface == surface && b.action == Action::Browse)
                {
                    if uses(b) == 0 {
                        writeln!(
                            out,
                            "Hide the {} hint? {opens} opens, no browser launches.",
                            b.counter()
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn print(mut self) -> App<()> {
        let mut out = io::stdout().lock();
        writeln!(
            out,
            "Tracking {} · {}s enabled · {} to {} UTC",
            if self.paused { "disabled" } else { "enabled" },
            self.seconds,
            self.start,
            self.end
        )?;
        self.suggestions(&mut out)?;
        writeln!(
            out,
            "Surface.action.entry\tUses\tPer enabled week\tLast use UTC"
        )?;
        let mut rows = inventory()
            .map(|b| (b.counter(), b.action.definition().1))
            .collect::<Vec<_>>();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        for (id, policy) in rows {
            let count = self.counts.remove(&id);
            match policy {
                Policy::Exempt(reason) => writeln!(out, "{id}\tuntracked\t—\t{reason}")?,
                Policy::Track | Policy::WithMenu(_) => {
                    let (n, last) = count.unwrap_or_else(|| (0, "never".into()));
                    let rate = if self.seconds > 0 {
                        format!("{:.2}", n as f64 * WEEK as f64 / self.seconds as f64)
                    } else {
                        "—".into()
                    };
                    writeln!(out, "{id}\t{n}\t{rate}\t{last}")?;
                }
            }
        }
        if !self.counts.is_empty() {
            writeln!(out, "Historical IDs outside the current inventory")?;
            for (id, (n, last)) in self.counts {
                writeln!(out, "{id}\t{n}\t—\t{last}")?;
            }
        }
        Ok(())
    }
}
