//! Read-only project views. All three use the same local Overview snapshot.
use super::*;
use chrono::{Local, TimeZone};
use session_rows::TaskState;
use std::collections::{HashMap, HashSet};
use usage::Action;

type Lines = Vec<(String, u8)>;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum View {
    #[default]
    Branches,
    Pulse,
    Agents,
}

impl View {
    pub(super) fn change(&mut self, action: Action) -> bool {
        use View::*;
        *self = match (action, *self) {
            (Action::Branches, _) | (Action::NextView, Agents) | (Action::PreviousView, Pulse) => {
                Branches
            }
            (Action::Pulse, _) | (Action::NextView, Branches) | (Action::PreviousView, Agents) => {
                Pulse
            }
            (Action::AgentMap, _)
            | (Action::NextView, Pulse)
            | (Action::PreviousView, Branches) => Agents,
            _ => return false,
        };
        true
    }

    pub(super) fn draw(self, ui: &mut Screen, data: &Snapshot, offset: usize) -> App<usize> {
        let width = (ui.w - 2).min(112);
        let x = (ui.w - width) / 2;
        ui.put(
            0,
            x,
            string(&data.p["name"]),
            width,
            ui.paint(ACCENT).bold(),
        );
        let mut pos = x;
        for (tab, title) in [
            (Self::Branches, "1 Branches"),
            (Self::Pulse, "2 Pulse"),
            (Self::Agents, "3 Agents"),
        ] {
            ui.put(
                2,
                pos,
                title,
                title.len(),
                ui.tone(if self == tab { ACCENT } else { MUTED }, self == tab),
            );
            pos += title.len() + 2;
        }
        let lines = match self {
            Self::Branches => branches(data, width)?,
            Self::Pulse => pulse(data, width, now()),
            Self::Agents => agents(data, width)?,
        };
        let count = ui.h - 6;
        let offset = offset.min(lines.len().saturating_sub(count));
        let mut footer = "Tab Next  j/k Scroll  Esc Back".to_owned();
        if lines.len() > count && width >= 48 {
            footer.push_str(&format!(
                "    {}–{} of {}",
                offset + 1,
                offset + count,
                lines.len()
            ));
        }
        for (i, (line, color)) in lines.iter().skip(offset).take(count).enumerate() {
            ui.put(i + 4, x, line, width, ui.paint(*color));
        }
        ui.put(ui.h - 1, x, &footer, width, ui.paint(MUTED));
        Ok(offset)
    }
}

fn summary(snapshot: &V) -> String {
    let mut counts = [0; 4];
    for pr in list(&snapshot["prs"]) {
        counts[match string(&pr["state"]) {
            "OPEN" => 1,
            "MERGED" => 2,
            "CLOSED" => 3,
            _ => 0,
        }] += 1;
    }
    let mut parts = Vec::new();
    if yes(&snapshot["stale"]) {
        parts.push(
            if counts == [0; 4] {
                "PR unavailable"
            } else {
                "stale"
            }
            .to_owned(),
        );
    }
    for (n, label) in counts
        .into_iter()
        .zip(["pending", "open", "merged", "closed"])
    {
        if n > 0 {
            parts.push(format!("{n} {label}"));
        }
    }
    parts.join(" · ")
}

// A vertical lane stays open through the last task that forks from it.
// A crossing is distinct from a parent junction. Names survive rail overflow.
fn fork(lanes: &[Option<&V>], slot: usize, parents: &[V]) -> String {
    let mut sources = vec![false; lanes.len()];
    let (mut left, mut right) = (slot, slot);
    for (k, lane) in lanes.iter().enumerate() {
        if parents.is_empty() && k == 0 || lane.is_some_and(|t| parents.contains(&t["id"])) {
            sources[k] = true;
            left = left.min(k);
            right = right.max(k);
        }
    }
    let mut rail = String::new();
    for (k, lane) in lanes.iter().enumerate() {
        rail.push(if k == slot {
            '●'
        } else if sources[k] {
            if k == left {
                '├'
            } else if k == right {
                '┤'
            } else {
                '◆'
            }
        } else if left < k && k < right {
            if lane.is_some() {
                '┼'
            } else {
                '─'
            }
        } else if lane.is_some() {
            '│'
        } else {
            ' '
        });
        rail.push(if (left..right).contains(&k) {
            '─'
        } else {
            ' '
        });
    }
    rail
}

fn visible(data: &Snapshot) -> impl Iterator<Item = &V> {
    data.rows.iter().filter(|row| !yes(&row["hidden"]))
}

fn branches(data: &Snapshot, width: usize) -> App<Lines> {
    let tasks = list(&data.p["tasks"]);
    let lead = db::leader(&data.p);
    let rows: HashMap<_, _> = visible(data)
        .map(|r| (string(&r["task"]["id"]), r))
        .collect();
    let names: HashMap<_, _> = tasks
        .iter()
        .map(|t| (string(&t["id"]), string(&t["name"])))
        .collect();
    let mut ordered: Vec<_> = tasks
        .iter()
        .filter(|t| rows.contains_key(string(&t["id"])) && t["id"] != lead["id"])
        .collect();
    let mut active = HashSet::new();
    for t in ordered.iter().rev() {
        if !yes(&t["finished"]) || active.contains(string(&t["id"])) {
            active.insert(string(&t["id"]));
            active.extend(list(&t["after"]).iter().map(string));
        }
    }
    ordered.sort_by_key(|t| !active.contains(string(&t["id"])));
    let mut last = HashMap::new();
    for (i, t) in ordered.iter().enumerate() {
        for dep in list(&t["after"]) {
            last.insert(string(dep), i);
        }
    }
    let root = if let Some(row) = rows.get(string(&lead["id"])) {
        let mut label = format!("● {}  ·  lead", string(&lead["name"]));
        let prs = summary(&row["snapshot"]);
        if !prs.is_empty() {
            label.push_str(&format!("  · {prs}"));
        }
        label
    } else {
        format!("● {}  ·  project", string(&data.p["name"]))
    };
    let mut lines = vec![(root, ACCENT)];
    let mut lanes = vec![Some(lead)];
    let mut history = false;
    for (i, t) in ordered.iter().enumerate() {
        let id = string(&t["id"]);
        if !history && !active.contains(id) {
            history = true;
            for lane in lanes.iter_mut().skip(1) {
                if lane.is_some_and(|t| last.get(string(&t["id"])).is_none_or(|end| *end < i)) {
                    *lane = None;
                }
            }
            while lanes.last() == Some(&None) {
                lanes.pop();
            }
            lines.push(("│  Earlier work".into(), MUTED));
        }
        let parents = list(&t["after"]);
        let slot = lanes
            .iter()
            .position(Option::is_none)
            .unwrap_or(lanes.len());
        let rail = if slot < (width / 7).clamp(3, 14) {
            if slot == lanes.len() {
                lanes.push(None);
            }
            lanes[slot] = Some(t);
            fork(&lanes, slot, parents)
        } else {
            "│ … ● ".into()
        };
        let row = rows[id];
        let state = TaskState::read(&data.p, row)?;
        let mut label = string(&t["name"]).to_owned();
        if !parents.is_empty() && !matches!(state, TaskState::Waiting(_)) {
            let deps = parents
                .iter()
                .map(|d| names.get(string(d)).copied().unwrap_or("?"))
                .collect::<Vec<_>>();
            label.push_str(&format!("  ← {}", deps.join(", ")));
        }
        label.push_str(&format!("  · {}", state.label(&data.p)?));
        let prs = summary(&row["snapshot"]);
        if !prs.is_empty() {
            label.push_str(&format!("  · {prs}"));
        }
        let color = if state.inactive() {
            MUTED
        } else if matches!(state, TaskState::Waiting(_)) {
            NOTE
        } else {
            0
        };
        for (n, part) in terminal::wrap(&terminal::clean(&label), width - rail.width())
            .iter()
            .enumerate()
        {
            let prefix = if n == 0 {
                rail.clone()
            } else {
                " ".repeat(rail.width())
            };
            lines.push((prefix + part, color));
        }
        for k in 1..lanes.len() {
            let Some(done) = lanes[k] else { continue };
            if !yes(&done["finished"]) || last.get(string(&done["id"])).is_some_and(|end| *end > i)
            {
                continue;
            }
            lanes[k] = None;
            if done["finished"] != "finished" {
                continue;
            }
            let mut join = String::from("├");
            for (j, lane) in lanes.iter().enumerate().skip(1) {
                join.push_str(match (j.cmp(&k), lane.is_some()) {
                    (std::cmp::Ordering::Equal, _) => "─╯",
                    (std::cmp::Ordering::Less, true) => "─┼",
                    (std::cmp::Ordering::Less, false) => "──",
                    (_, true) => " │",
                    (_, false) => "  ",
                });
            }
            if done["id"] != t["id"] {
                join.push_str(&format!("  ✓ {}", string(&done["name"])));
            }
            lines.push((join, GOOD));
        }
    }
    if ordered.is_empty() {
        lines.push(("No visible branches yet".into(), MUTED));
    }
    Ok(lines)
}

fn pulse(data: &Snapshot, width: usize, now: f64) -> Lines {
    let events = list(&data.p["events"]);
    let mut records = Vec::new();
    for event in events {
        let Some(at) = event["at"].as_f64() else {
            continue;
        };
        let mut msg = string(&event["message"]).to_owned();
        if let Some((actor, update)) = msg.split_once(" · ") {
            if let Some((verb @ ("claimed" | "completed" | "released"), plan)) =
                update.split_once(' ')
            {
                if list(&data.p["tasks"]).iter().any(|t| t["name"] == plan) {
                    msg = format!("{plan} · {verb} by {actor}");
                }
            }
        }
        records.push((at, 0, msg));
    }
    for pr in list(&data.prs["prs"]) {
        for (field, kind, verb) in [("createdAt", 1, "Opened"), ("mergedAt", 2, "Merged")] {
            if let Some(at) = timestamp(string(&pr[field])) {
                records.push((
                    at,
                    kind,
                    format!("{verb} #{} · {}", pulls::number(pr), string(&pr["title"])),
                ));
            }
        }
    }
    records.retain(|(at, ..)| *at > 0. && *at <= now);
    records.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut lines = vec![];
    let colors = [ACCENT, PURPLE, GOOD];
    let date = |stamp: f64, fmt: &str| {
        Local
            .timestamp_opt(stamp as i64, 0)
            .single()
            .map(|d| d.format(fmt).to_string())
            .unwrap_or_default()
    };
    if let Some((oldest, ..)) = records.last() {
        let start = oldest.min(now - 60.);
        let size = width - 9;
        let step = (now - start) / size as f64;
        let mut bins = vec![[0u32; 3]; size];
        for (stamp, kind, _) in &records {
            bins[(((stamp - start) / step) as usize).min(size - 1)][*kind] += 1;
        }
        let cutoff = if events.len() >= 100 {
            events[0]["at"].as_f64().unwrap_or_default()
        } else {
            0.
        };
        let left = date(
            start,
            if now - start < 86400. {
                "%H:%M"
            } else {
                "%m/%d"
            },
        );
        lines.push((format!("         {left}{}now", "─".repeat(size - 8)), MUTED));
        for (kind, name) in ["Work", "Opened", "Merged"].iter().enumerate() {
            let mut line = format!("{name:<9}");
            for (i, bin) in bins.iter().enumerate() {
                line.push(if kind == 0 && start + (i + 1) as f64 * step <= cutoff {
                    ' '
                } else {
                    match bin[kind] {
                        0 => '·',
                        1 => '░',
                        2..=3 => '▒',
                        4..=7 => '▓',
                        _ => '█',
                    }
                });
            }
            lines.push((line, colors[kind]));
        }
        lines.push(("░ 1   ▒ 2–3   ▓ 4–7   █ 8+".into(), MUTED));
    } else {
        lines.push(("No dated activity yet".into(), MUTED));
    }
    let prs = summary(&data.prs);
    if !prs.is_empty() {
        lines.push((prs, PURPLE));
    }
    if !records.is_empty() {
        lines.push(("Recent activity".into(), ACCENT));
    }
    for (stamp, kind, msg) in records {
        lines.push((
            format!("{}  {msg}", date(stamp, "%m/%d %H:%M")),
            if kind == 0 { 0 } else { colors[kind] },
        ));
    }
    lines
}

fn agents(data: &Snapshot, width: usize) -> App<Lines> {
    let mut live = vec![];
    let mut waiting: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut claims: HashMap<&str, Vec<&str>> = HashMap::new();
    for row in visible(data) {
        let t = &row["task"];
        let name = string(&t["name"]);
        match TaskState::read(&data.p, row)? {
            TaskState::Waiting(deps) => {
                for dep in deps {
                    waiting.entry(dep).or_default().push(name);
                }
            }
            TaskState::Claimed(owner) => claims.entry(owner.0).or_default().push(name),
            state @ TaskState::Running { .. } => {
                let mut panes: Vec<_> = list(&row["panes"])
                    .iter()
                    .filter(|v| yes(&v["codex"]))
                    .collect();
                if panes.is_empty() {
                    continue;
                }
                let main = routing::main_pane(t, list(&row["panes"]));
                panes.sort_by_key(|v| main != Some(*v));
                // A secondary agent can need an answer while the main pane works.
                let mut rank = priority::task(row, &state).key();
                for pane in &panes {
                    let agent = AgentStatus::from(string(&pane["state"]));
                    let next = priority::work(Some(agent), attention::stamp(pane), &V::Null);
                    rank = rank.min(next.key());
                }
                live.push((rank, t, panes, main));
            }
            _ => (),
        }
    }
    live.sort_by_key(|v| v.0);
    let mut lines = vec![];
    if live.is_empty() {
        lines.push(("No live Codex agents".into(), MUTED));
    }
    for (_, task, panes, main) in live {
        let name = string(&task["name"]);
        lines.push((
            format!("● {name}  /  {}", draw::short(&task["repo"])),
            ACCENT,
        ));
        let mut links = vec![];
        for pane in &panes {
            let status = AgentStatus::from(string(&pane["state"])).presentation();
            let mut title = string(&pane["title"]);
            let primary = main == Some(*pane);
            if primary && title.is_empty() {
                title = ["tab", "status", "prompt"]
                    .iter()
                    .map(|k| string(&task[*k]))
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
            }
            if title.is_empty() {
                title = string(&pane["id"]);
            }
            let role = if primary && panes.len() > 1 {
                "Main · "
            } else {
                ""
            };
            links.push((format!("{role}{} · {title}", status.title), status.color));
        }
        for plan in claims.remove(string(&task["id"])).unwrap_or_default() {
            links.push((format!("owns {plan}"), PURPLE));
        }
        for dep in waiting.remove(name).unwrap_or_default() {
            links.push((format!("{dep} waits on {name}"), NOTE));
        }
        for (i, (label, color)) in links.iter().enumerate() {
            let edge = if i + 1 == links.len() {
                "╰── "
            } else {
                "├── "
            };
            for (n, part) in terminal::wrap(&terminal::clean(label), width - 4)
                .into_iter()
                .enumerate()
            {
                lines.push((
                    format!("{}{part}", if n == 0 { edge } else { "    " }),
                    *color,
                ));
            }
        }
        lines.push((String::new(), 0));
    }
    if !waiting.is_empty() {
        lines.push(("Waiting on other tasks".into(), NOTE));
        let mut rest: Vec<_> = waiting.into_iter().collect();
        rest.sort_by_key(|v| v.0);
        for (name, deps) in rest {
            lines.push((format!("  {}  ←  {name}", deps.join(", ")), 0));
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_is_not_closed() {
        assert_eq!(summary(&json!({"stale":true})), "PR unavailable");
        assert_eq!(
            summary(
                &json!({"prs":[{"state":"?"},{"state":"OPEN"},{"state":"MERGED"},{"state":"CLOSED"}]})
            ),
            "1 pending · 1 open · 1 merged · 1 closed"
        );
    }

    #[test]
    fn parallel_work_and_claims() -> App<()> {
        let p = json!({"tasks":[
            {"id":"a","name":"api","root":"api"},
            {"id":"b","name":"ui"},
            {"id":"c","name":"ship","after":["a","b"]},
            {"id":"d","name":"docs","finished":"finished","claimed_by":"a"}
        ]});
        let mut rows: Vec<_> = list(&p["tasks"])
            .iter()
            .map(|t| json!({"task":t}))
            .collect();
        rows[0]["panes"] = json!([{"codex":true,"title":"Retry tests","state":"working"},{"codex":true,"title":"Review","state":"blocked"}]);
        let data = Snapshot {
            p,
            rows,
            ..Default::default()
        };
        let tree = branches(&data, 80)?;
        assert!(tree
            .iter()
            .any(|(s, _)| s.contains("│ ├─◆─● ship  · Wait for api, ui")));
        assert!(tree.iter().any(|(s, _)| s.contains("Completed by api")));
        assert!(tree.iter().any(|(s, _)| s.contains("├─╯")));
        assert!(branches(&data, 30)?.iter().all(|(s, _)| s.width() <= 30));
        let map = agents(&data, 80)?;
        for part in [
            "Working · Retry tests",
            "Needs input · Review",
            "ship waits on api",
            "ship  ←  ui",
        ] {
            assert_eq!(map.iter().filter(|(s, _)| s.contains(part)).count(), 1);
        }
        Ok(())
    }

    #[test]
    fn secondary_question_outranks_agent_error() -> App<()> {
        let mut data = Snapshot {
            rows: vec![
                json!({"task":{"id":"a","name":"api"},"state":"error","panes":[{"codex":true,"state":"error"}]}),
                json!({"task":{"id":"b","name":"ui"},"state":"working","panes":[
                    {"codex":true,"state":"working"},{"codex":true,"state":"blocked"}
                ]}),
            ],
            ..Default::default()
        };
        assert!(agents(&data, 80)?[0].0.contains("● ui"));
        data.rows[1]["panes"][1]["state"] = json!("working");
        assert!(agents(&data, 80)?[0].0.contains("● api"));
        Ok(())
    }

    #[test]
    fn hidden_rows_stay_out_of_branches_and_agents() -> App<()> {
        let t = json!({"id":"hidden","name":"Hidden"});
        let data = Snapshot {
            p: json!({"tasks":[t]}),
            rows: vec![json!({"task":t,"hidden":true,"panes":[{"codex":true}]})],
            ..Default::default()
        };
        assert_eq!(branches(&data, 80)?[1].0, "No visible branches yet");
        assert_eq!(agents(&data, 80)?[0].0, "No live Codex agents");
        Ok(())
    }

    #[test]
    fn pulse_uses_only_available_evidence() {
        let mut data = Snapshot::default();
        assert_eq!(pulse(&data, 30, 1000.)[0].0, "No dated activity yet");
        let mut events = vec![json!({"at":900,"message":"api · claimed docs"}); 99];
        events.push(json!({"at":950,"message":"api · completed docs"}));
        data.p = json!({"tasks":[{"name":"api"},{"name":"docs"}],"events":events});
        data.prs = json!({"prs":[{"number":8,"createdAt":"1970-01-01T00:01:00Z","mergedAt":"1970-01-01T00:14:00Z"},{"createdAt":"unknown","state":"?"}]});
        let lines = pulse(&data, 40, 1000.);
        assert!(lines[1].0.starts_with("Work                      "));
        assert!(lines[1].0.contains('█'));
        assert!(lines[2].0.contains('░'));
        assert!(lines[3].0.contains('░'));
        assert!(lines
            .iter()
            .any(|(s, _)| s.ends_with("docs · completed by api")));
    }
}
