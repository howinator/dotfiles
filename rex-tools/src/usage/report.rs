// Read a consistent SQLite snapshot. Outcomes can arrive after the close
// or the end of the requested range, so resolve links before filtering.
use super::*;
use chrono::{DateTime, NaiveDate};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

const HELP: &str = "report [--since YYYY-MM-DD] [--until YYYY-MM-DD] [--build ID] [--actor human|agent|automation|unknown]";
const DAY: i64 = 86_400_000;
fn date(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms).map_or_else(
        || "-".into(),
        |d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    )
}
fn midnight(s: &str) -> App<i64> {
    Ok(NaiveDate::parse_from_str(s, "%Y-%m-%d")?
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis())
}
struct Filter<'a> {
    start: i64,
    end: i64,
    actor: Option<&'a str>,
    build: Option<&'a str>,
}
impl<'a> Filter<'a> {
    fn parse(options: &[&'a str]) -> App<Self> {
        let mut f = Self {
            start: 0,
            end: i64::MAX,
            actor: None,
            build: None,
        };
        for pair in options.chunks(2) {
            match *pair {
                ["--since", s] => f.start = midnight(s)?,
                ["--until", s] => f.end = midnight(s)?,
                ["--actor", a @ ("human" | "agent" | "automation" | "unknown")] => {
                    f.actor = Some(a)
                }
                ["--build", b] => f.build = Some(b),
                _ => return Err(HELP.into()),
            }
        }
        if f.start >= f.end {
            return Err("Empty date range".into());
        }
        Ok(f)
    }
    fn time(&self, t: i64) -> bool {
        (self.start..self.end).contains(&t)
    }
}

#[derive(Default)]
struct Stats {
    outcomes: Map<String, usize>,
    days: Set<i64>,
    last: i64,
    paths: Map<String, usize>,
}
impl Stats {
    fn add(&mut self, at: i64, outcome: &str, path: String) {
        *self.outcomes.entry(outcome.into()).or_default() += 1;
        if matches!(outcome, "success" | "unknown") {
            self.days.insert(at / DAY);
            self.last = self.last.max(at);
        }
        *self.paths.entry(path).or_default() += 1;
    }
    fn count(&self, key: &str) -> usize {
        self.outcomes.get(key).copied().unwrap_or_default()
    }
}
fn describe(counts: &Map<String, usize>) -> String {
    counts
        .iter()
        .map(|(k, n)| format!("{k}={n}"))
        .collect::<Vec<_>>()
        .join(",")
}
fn navigation(id: &str) -> bool {
    matches!(
        id,
        "move"
            | "scroll"
            | "panel"
            | "back"
            | "quit"
            | "cancel"
            | "next"
            | "navigate"
            | "pane.focus"
            | "pane.focus_next"
            | "pane.focus_previous"
            | "client.tab.next"
            | "client.tab.previous"
            | "session.previous"
            | "session.next"
            | "tab_by_index"
            | "session_by_index"
    )
}
#[derive(Default)]
struct RecordingGaps {
    edges: Set<i64>,
    pauses: Map<i64, i64>,
    unknown: bool,
}
impl RecordingGaps {
    fn complete(&self, start: i64, end: i64) -> bool {
        // A visit entirely within a pause crosses neither boundary.
        !self.unknown
            && start <= end
            && self.edges.range(start..=end).next().is_none()
            && self
                .pauses
                .range(..=start)
                .next_back()
                .is_none_or(|(_, resume)| *resume < start)
    }
}

#[derive(Default)]
struct Visit {
    name: String,
    from: String,
    selected: bool,
    stamp: Option<i64>,
    opened_ms: i64,
    closed_ms: i64,
    duration: Option<i64>,
    parent: Option<i64>,
    engaged: bool,
}
#[derive(Default)]
struct Visits {
    total: usize,
    closed: usize,
    abandoned: usize,
    active: usize,
    interrupted: usize,
    uncertain: usize,
    ms: i64,
}
fn live(stamp: i64) -> bool {
    let path = support::state("rex-usage").join(format!("visit-{stamp}"));
    std::fs::File::open(path)
        .is_ok_and(|f| matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
}

type Catalog = Map<Entry, String>;
// Evidence comes from the observed surface, never from an unrelated
// command on the same machine. Avoid counting overlapping previews twice.
#[derive(Default)]
struct Window {
    days: Set<i64>,
    spans: Vec<(i64, i64)>,
}
impl Window {
    fn observe(&mut self, t: i64, edges: &Set<i64>) {
        self.days.insert(t / DAY);
        if let Some((_, last)) = self.spans.last_mut() {
            if t - *last <= 1_800_000 && edges.range(*last..=t).next().is_none() {
                *last = t;
                return;
            }
        }
        self.spans.push((t, t));
    }
}
fn seconds_available(mut spans: Vec<(i64, i64)>) -> i64 {
    spans.sort_unstable();
    let mut until = 0;
    let mut total = 0;
    for (start, end) in spans {
        total += (end - start.max(until)).max(0);
        until = until.max(end);
    }
    total / 1000
}
fn dimension(p: &V, key: &str) -> String {
    p[key]
        .as_str()
        .unwrap_or("unknown")
        .chars()
        .filter(|c| c.is_ascii_graphic())
        .take(96)
        .collect()
}

pub(super) fn run(options: &[&str]) -> App<()> {
    let filter = Filter::parse(options)?;
    let path = support::state("rex-usage").join("counts.sqlite");
    let mut db = if path.exists() {
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?
    } else {
        rusqlite::Connection::open_in_memory()?
    };
    let tx = db.transaction()?;
    let current: Catalog = entries().map(|(k, v)| (k, v.into())).collect();
    let mut rows: Map<Entry, Stats> = current
        .keys()
        .cloned()
        .map(|k| (k, Stats::default()))
        .collect();
    let mut catalogs = Map::new();
    if tx.table_exists(None, "inventories")? {
        for row in tx
            .prepare("SELECT version,entries FROM inventories")?
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        {
            let (v, data) = row?;
            let items: Vec<(Entry, String)> = serde_json::from_str(&data)?;
            catalogs.insert(v, items.into_iter().collect::<Catalog>());
        }
    }
    catalogs.insert(VERSION.into(), current.clone());
    // Visits are selected by opening time, but may close after --until.
    // Keep the full recording timeline separate from range-scoped warnings.
    let mut gaps = RecordingGaps::default();
    let (paused, cutoff): (bool, i64) = if tx.table_exists(None, "recording")? {
        tx.query_row("SELECT paused,cutoff_ns/1000000 FROM recording", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
    } else {
        (false, 0)
    };
    println!("UTC · build {BUILD} · inventory {VERSION} · paused={paused}");
    let marker = support::state("rex-usage").join("incomplete");
    gaps.unknown = marker.exists();
    let mut incomplete = gaps.unknown;
    if let Ok(mut data) = std::fs::read_to_string(marker) {
        // Early previews appended a 13-digit millisecond stamp directly
        // to the legacy '1'. Recover both records only in this snapshot.
        if data.starts_with('1')
            && data
                .split_whitespace()
                .next()
                .is_some_and(|stamp| stamp.len() == 14 && stamp.bytes().all(|b| b.is_ascii_digit()))
        {
            data.insert(1, '\n');
        }
        incomplete = data.trim().is_empty();
        gaps.unknown = incomplete;
        // Two writers can both observe the legacy byte and add a separator.
        for line in data.lines().filter(|line| !line.trim().is_empty()) {
            let mut fields = line.split_whitespace();
            let t = fields
                .next()
                .and_then(|n| n.parse::<i64>().ok())
                .unwrap_or_default();
            let dropped = fields
                .next()
                .and_then(|n| n.parse::<usize>().ok())
                .map_or_else(|| "unknown".to_owned(), |n| n.to_string());
            gaps.edges.insert(t);
            gaps.unknown |= t < 1_000_000_000_000;
            if t < 1_000_000_000_000 || filter.time(t) {
                println!(
                    "Incomplete collection · dropped={dropped} or drain timeout · {}",
                    if t < 1_000_000_000_000 {
                        "unknown".into()
                    } else {
                        date(t)
                    }
                );
                incomplete = true;
            }
        }
    }
    let mut stopped = None;
    if tx.table_exists(None, "boundaries")? {
        for r in tx
            .prepare("SELECT at_ms,paused FROM boundaries ORDER BY at_ms,rowid")?
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)))?
        {
            let (t, pause) = r?;
            gaps.edges.insert(t);
            if pause {
                stopped = Some(t)
            } else if let Some(start) = stopped.take() {
                gaps.pauses.insert(start, t);
                if start < filter.end && t >= filter.start {
                    println!("Paused {} to {}", date(start), date(t));
                    incomplete = true;
                }
            }
        }
    }
    // A paused v1 database has no boundary until the first resume.
    if paused && cutoff > 0 && stopped.is_none() {
        stopped = Some(cutoff);
        gaps.edges.insert(cutoff);
    }
    if let Some(start) = stopped {
        gaps.pauses.insert(start, i64::MAX);
    } else if paused {
        gaps.unknown = true;
    }
    if let Some(t) = stopped.filter(|t| *t < filter.end) {
        println!("Paused since {}", date(t));
        incomplete = true;
    }
    let mut visits = Map::<i64, Visit>::new();
    let mut windows = Map::<(String, String, String), Window>::new();
    let mut actors = Map::new();
    let mut volume = Map::new();
    let mut unlinked = 0;
    if tx.table_exists(None, "events")? {
        let mut stmt = tx.prepare(
            "SELECT id,timestamp_ms,event,properties FROM events ORDER BY timestamp_ms,id",
        )?;
        let mut data = stmt.query([])?;
        while let Some(row) = data.next()? {
            let id: i64 = row.get(0)?;
            let at: i64 = row.get(1)?;
            let event: String = row.get(2)?;
            let p: V = serde_json::from_str(row.get_ref(3)?.as_str()?)?;
            let field = |k| dimension(&p, k);
            let (actor, build, version) = (field("actor"), field("build"), field("inventory"));
            let within = filter.time(at) && filter.build.is_none_or(|b| b == build);
            let selected = within && filter.actor.is_none_or(|a| a == actor);
            let surface = field("surface");
            let menu = field("menu");
            let open = p["open_id"].as_i64();
            if selected && event != "rex.state" && event != "menu.close" {
                let channel = if surface == "unknown" {
                    menu.clone()
                } else {
                    surface.clone()
                };
                windows
                    .entry((build, version, channel))
                    .or_default()
                    .observe(at, &gaps.edges);
            }
            if event == "menu.close" {
                if let Some(i) = open {
                    let v = visits.entry(i).or_default();
                    v.closed_ms = at;
                    v.duration = p["duration_ms"].as_i64();
                }
                continue;
            }
            let opening = event == "menu.open";
            if opening {
                let v = visits.entry(id).or_default();
                v.name = menu.clone();
                v.from = field("from");
                v.selected = selected;
                v.opened_ms = at;
                v.parent = p["parent_open_id"].as_i64();
                v.stamp = p["opened_ns"].as_i64();
                // Generic pickers reuse the selection binding to name the
                // visit. Only its action/attempt row carries the outcome.
                // WithMenu openings have their own ID on the caller's surface.
                if surface == "Picker" || p.get("binding").is_none() {
                    continue;
                }
            } else if event != "action" && event != "attempt" {
                continue;
            }
            let action = if opening { menu } else { field("action") };
            // The v1 dispatcher emitted actions only on Ok. Lua callbacks
            // could return Ok after queueing an unconfirmed client command.
            let legacy_success = event == "action"
                && p["v"] == 1
                && p.get("outcome").is_none()
                && !matches!(surface.as_str(), "Lua" | "unknown" | "");
            let outcome = if opening || legacy_success {
                "success".into()
            } else {
                field("outcome")
            };
            if !navigation(&action) {
                if let Some(i) = open {
                    visits.entry(i).or_default().engaged = true;
                } else if selected && surface == "Close" {
                    unlinked += 1
                }
            }
            if !selected {
                continue;
            }
            if !opening {
                *volume
                    .entry(if navigation(&action) {
                        "navigation".into()
                    } else {
                        "feature".into()
                    })
                    .or_default() += 1;
                *actors.entry(actor).or_default() += 1
            }
            let path = if p["via"].is_string() {
                format!("{}.{}", field("from"), field("via"))
            } else if let Some(v) = open.and_then(|i| visits.get(&i)) {
                format!("{}>{}", v.from, v.name)
            } else if opening {
                field("from")
            } else {
                "direct/unknown".into()
            };
            rows.entry((surface, action, field("binding")))
                .or_default()
                .add(at, &outcome, path);
        }
    }
    tx.commit()?;
    println!(
        "Actors {} · unlinked Close operations {unlinked}",
        describe(&actors)
    );
    println!("Invocations {}", describe(&volume));
    println!("BUILD\tINVENTORY\tSURFACE\tFIRST\tLAST\tOBSERVED_SECONDS");
    for ((build, version, surface), w) in &windows {
        for &(start, end) in &w.spans {
            println!(
                "{build}\t{version}\t{surface}\t{}\t{}\t{}",
                date(start),
                date(end),
                (end - start) / 1000
            );
        }
        if let Some(c) = catalogs.get(version) {
            for key in c.keys() {
                rows.entry(key.clone()).or_default();
            }
        }
    }
    // A parent row is inserted before its children. Walk back through nested
    // pickers after all receipts arrive, without counting another invocation.
    let mut engaged_parents = Set::new();
    for (&id, visit) in visits.iter_mut().rev() {
        visit.engaged |= engaged_parents.remove(&id);
        if visit.engaged {
            engaged_parents.extend(visit.parent);
        }
    }
    let mut menus = Map::<(String, String), Visits>::new();
    for name in super::SCREENS {
        if !visits
            .values()
            .any(|v| v.selected && v.name == format!("{name:?}"))
        {
            menus.entry((format!("{name:?}"), "-".into())).or_default();
        }
    }
    for v in visits.values().filter(|v| v.selected) {
        let m = menus.entry((v.name.clone(), v.from.clone())).or_default();
        m.total += 1;
        if let Some(ms) = v.duration {
            m.closed += 1;
            m.ms += ms;
            if v.stamp.is_some() && !v.engaged && gaps.complete(v.opened_ms, v.closed_ms) {
                m.abandoned += 1
            }
        } else if v.stamp.is_some_and(live) {
            m.active += 1
        } else if v.stamp.is_some() {
            m.interrupted += 1
        } else {
            m.uncertain += 1
        }
    }
    println!("MENU\tFROM\tVISITS\tCLOSED\tTOTAL_MS\tABANDONED\tSTILL_OPEN\tINTERRUPTED\tUNMATCHED_LEGACY");
    for ((menu, from), m) in menus {
        println!(
            "{menu}\t{from}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            m.total, m.closed, m.ms, m.abandoned, m.active, m.interrupted, m.uncertain
        );
    }
    println!("SURFACE\tACTION\tBINDING\tKIND\tUSES\tDAYS\tLAST_USED\tCOVERAGE\tINSTRUMENTATION\tAVAILABLE_SECONDS\tATTEMPTS\tSUCCESS\tFAILED\tREJECTED\tCANCELLED\tUNKNOWN\tALTERNATIVES\tPATHS");
    for (entry, stats) in &rows {
        let (surface, action, key) = entry;
        let mut spans = Vec::new();
        let mut days = Set::new();
        let mut partial = paused && stopped.is_none();
        for ((_, version, s), w) in &windows {
            if s != surface {
                continue;
            }
            match catalogs
                .get(version)
                .and_then(|c| c.get(entry))
                .map(String::as_str)
            {
                Some("tracked" | "attempt-only") => {
                    spans.extend_from_slice(&w.spans);
                    days.extend(w.days.iter().copied());
                }
                _ => partial = true,
            }
        }
        let seconds = seconds_available(spans);
        let attempts: usize = stats.outcomes.values().sum();
        let coverage = match current.get(entry).map(String::as_str) {
            None => "historical",
            Some("uninstrumented") => "uninstrumented",
            _ if incomplete || partial || days.is_empty() => "incomplete",
            _ if days.len() < 7 || seconds < 3600 => "too-new",
            _ if attempts == 0 => "unused",
            Some(policy) => policy,
        };
        let kind = if navigation(action) {
            "navigation"
        } else if action.ends_with("_menu") && action != "merge_menu" {
            "menu"
        } else {
            "feature"
        };
        let alternatives = current
            .keys()
            .filter(|other| other.1 == *action && *other != entry)
            .map(|(s, _, k)| format!("{s}.{k}"))
            .collect::<Vec<_>>()
            .join(",");
        let policy = current.get(entry).map_or("unknown", String::as_str);
        let last = if stats.days.is_empty() {
            "-".into()
        } else {
            date(stats.last)
        };
        let [ok, failed, rejected, cancelled, unknown] =
            ["success", "failed", "rejected", "cancelled", "unknown"].map(|k| stats.count(k));
        println!("{surface}\t{action}\t{key}\t{kind}\t{}\t{}\t{last}\t{coverage}\t{policy}\t{seconds}\t{attempts}\t{ok}\t{failed}\t{rejected}\t{cancelled}\t{unknown}\t{alternatives}\t{}",ok+unknown,stats.days.len(),describe(&stats.paths));
    }
    Ok(())
}
