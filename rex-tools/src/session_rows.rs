//! Shared Home, dashboard, Overview and status rows. Session and task IDs
//! remain stable even if a user edits the label or the agent changes title.
use super::*;
use registry as db;
use support::*;
use terminal::{clean, clip};

fn sync_tabs(p: &V, panes: &[V]) -> App<()> {
    let sid = field(p, "sid")?;
    let mut tabs = None;
    for t in list(&p["tasks"]) {
        let Some(title) = routing::main_pane(t, panes)
            .and_then(|v| v["title"].as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let title = clip(title, 48);
        if *t.get("tab").unwrap_or(&t["name"]) == title {
            continue;
        }
        let wid = field(t, "window")?;
        if tabs.is_none() {
            tabs = Some(windows(sid)?)
        }
        let label = string(&tabs.as_ref().unwrap()[wid]["label"]);
        let Some(updated) =
            index::rename(label, string(t.get("tab").unwrap_or(&t["name"])), &title)
        else {
            continue;
        };
        db::edit(|data| {
            let current = db::current(data, field(p, "id")?)?;
            let live = db::by_window(current, wid);
            if current["sid"] == sid
                && live["id"] == t["id"]
                && live.get("tab") == t.get("tab")
                && live.get("main_agent") == t.get("main_agent")
            {
                let i = db::index(current, field(t, "id")?)?;
                // A manual edit while acquiring the lock must win.
                if windows(sid)?[wid]["label"] == label {
                    rex(&["window", "rename", "-s", sid, "--", wid, &updated])?;
                    current["tasks"][i]["tab"] = json!(title)
                }
            }
            Ok(())
        })?;
    }
    Ok(())
}

fn snapshot_label(row: &mut V, id: &str, project: &V) -> App<()> {
    let mut snapshot = pr_cache::with_reviews(pr_cache::history(id)?, project);
    let missing = yes(&snapshot["stale"]);
    if let Some(prs) = snapshot["prs"].as_array_mut() {
        priority::mark_fixes(prs, project, std::slice::from_ref(row));
        priority::sort_pulls(prs, missing);
    }
    let prs = list(&snapshot["prs"]);
    let alert = prs
        .iter()
        .find(|p| p["state"] == "OPEN" && pulls::alerts(p).attention);
    let (summary, compact) = if prs.is_empty() {
        let msg = if missing { "PR ?" } else { "" };
        (msg.to_owned(), msg.to_owned())
    } else {
        let short = match alert {
            Some(p) => pulls::compact_alert(p).into(),
            None if prs.len() > 1 => format!("{} PRs", prs.len()),
            None => format!("#{}", pulls::number(&prs[0])),
        };
        (
            pulls::summary(prs, missing),
            if missing { format!("~{short}") } else { short },
        )
    };
    let prefix = pulls::aggregate(prs, missing).review_prefix();
    extend(
        row,
        json!({"pr":format!("{prefix}{summary}"),"compact_pr":format!("{prefix}{compact}"),"alert":alert.is_some(),"snapshot":snapshot}),
    );
    Ok(())
}

fn best(panes: &[V]) -> Option<&V> {
    panes.iter().min_by_key(|p| {
        (
            p["rank"].as_u64().unwrap_or(7),
            std::cmp::Reverse((attention::stamp(p) * 1_000_000.) as i64),
            string(&p["id"]),
        )
    })
}

fn pane_info(row: &mut V, pane: &V) {
    extend(
        row,
        json!({"state":pane["state"].as_str().unwrap_or("unknown"),"stamp":attention::stamp(pane),
        "block":pane["id"].as_str().unwrap_or("-"),"window":pane["window"],"pid":pane["pid"]}),
    )
}

fn task_row(session: &V, t: &V, project: &V) -> App<V> {
    let mut panes: Vec<_> = list(&session["panes"])
        .iter()
        .filter(|p| yes(&t["window"]) && p["window"] == t["window"])
        .cloned()
        .collect();
    let selected = routing::main_pane(t, &panes)
        .or_else(|| best(&panes))
        .unwrap_or(&V::Null);
    let id = selected["id"].clone();
    let key = db::cache_id(t)?;
    let mut row = json!({"group":session["group"],"session_id":session["session_id"],"primary":session["primary"],
        "task":t,"repo":t["repo"],"key":key,"label":format!("{} / {}",string(&session["label"]),field(t,"name")?)});
    pane_info(&mut row, selected);
    for pane in &mut panes {
        pane["selected"] = json!(pane["id"] == id)
    }
    row["window"] = t["window"].clone();
    row["panes"] = V::Array(panes);
    snapshot_label(&mut row, &key, project)?;
    Ok(row)
}

pub fn project_rows(p: &mut V) -> App<Vec<V>> {
    let sid = field(p, "sid")?.to_owned();
    let mut panes = panes(&sid, "")?;
    if routing::annotate(array_mut(&mut panes)?.iter_mut(), false).is_ok()
        && db::remember(p, list(&panes)).is_ok()
    {
        let _ = sync_tabs(p, list(&panes));
    }
    let primary = graphql::repo(string(&p["repo"])).ok().flatten();
    let session = json!({"session_id":sid,"panes":panes,"label":p["name"],"primary":primary});
    list(&p["tasks"])
        .iter()
        .map(|t| task_row(&session, t, p))
        .collect()
}

pub enum TaskState<'a> {
    Planned,
    Waiting(Vec<&'a str>),
    Claimed(TaskId<'a>),
    Completed(TaskId<'a>),
    Finished(&'a str),
    Cancelled,
    Running {
        agent: Option<AgentStatus>,
        ready: bool,
    },
    Closed,
}
impl<'a> TaskState<'a> {
    pub fn read(p: &'a V, row: &'a V) -> App<Self> {
        let t = &row["task"];
        let live = yes(&row["panes"]);
        Self::resolve(list(&p["tasks"]), t, live, || {
            let missing = t.get("main_agent").is_some()
                && routing::main_pane(t, list(&row["panes"])).is_none();
            (!missing).then(|| AgentStatus::from(string(&row["state"])))
        })
    }
    pub fn resolve(
        tasks: &'a [V],
        t: &'a V,
        live: bool,
        agent: impl FnOnce() -> Option<AgentStatus>,
    ) -> App<Self> {
        if yes(&t["claimed_by"]) {
            let owner = TaskId(field(t, "claimed_by")?);
            return Ok(if yes(&t["finished"]) {
                Self::Completed(owner)
            } else {
                Self::Claimed(owner)
            });
        }
        if yes(&t["finished"]) {
            return Ok(match field(t, "finished")? {
                "cancelled" => Self::Cancelled,
                s => Self::Finished(s),
            });
        }
        if live {
            return Ok(Self::Running {
                agent: agent(),
                ready: project::ready(t),
            });
        }
        if yes(&t["root"]) {
            return Ok(Self::Closed);
        }
        let deps = project::blockers(tasks, t);
        Ok(if deps.is_empty() {
            Self::Planned
        } else {
            Self::Waiting(deps)
        })
    }
    pub fn inactive(&self) -> bool {
        use TaskState::*;
        match self {
            Planned | Waiting(_) | Claimed(_) | Running { .. } => false,
            Completed(_) | Finished(_) | Cancelled | Closed => true,
        }
    }
    pub fn ensure_inactive(&self) -> App<()> {
        match self {
            Self::Planned | Self::Closed | Self::Waiting(_) => Ok(()),
            Self::Claimed(_)
            | Self::Completed(_)
            | Self::Finished(_)
            | Self::Cancelled
            | Self::Running { .. } => Err("Task already open or finished".into()),
        }
    }
    pub fn label(&self, p: &V) -> App<String> {
        Ok(match self {
            Self::Planned => "Planned".into(),
            Self::Waiting(deps) => format!("Wait for {}", deps.join(", ")),
            Self::Claimed(owner) => project::owner_label(list(&p["tasks"]), *owner, false)?,
            Self::Completed(owner) => project::owner_label(list(&p["tasks"]), *owner, true)?,
            Self::Finished(s) => (*s).into(),
            Self::Cancelled => "cancelled".into(),
            Self::Closed => "Closed".into(),
            Self::Running { agent: None, .. } => "B · Set main agent".into(),
            Self::Running {
                agent: Some(status),
                ready,
            } => format!(
                "{}{}",
                status.presentation().title,
                if *ready { " · Ready" } else { "" }
            ),
        })
    }
    pub fn compact(&self, p: &V, color: u8) -> App<(String, u8)> {
        match self {
            Self::Planned => Ok((self.label(p)?, terminal::NOTE)),
            Self::Waiting(_) => Ok(("Waiting".into(), terminal::MUTED)),
            Self::Claimed(_)
            | Self::Completed(_)
            | Self::Finished(_)
            | Self::Cancelled
            | Self::Running { .. }
            | Self::Closed => Ok((self.label(p)?, color)),
        }
    }
}
fn phase(p: &V, row: &V, state: &TaskState) -> App<String> {
    let mut label = state.label(p)?;
    let t = &row["task"];
    if let Some(reason) = t["dependency_override"].as_str() {
        label.push_str(&format!(" · {reason}"));
    } else if matches!(state, TaskState::Closed | TaskState::Claimed(_)) {
        let blockers = project::blockers(list(&p["tasks"]), t);
        if !blockers.is_empty() {
            label.push_str(&format!(" · Wait for {}", blockers.join(", ")))
        } else if yes(&t["tree_root"]) {
            label.push_str(" · Can start")
        }
    }
    Ok(label)
}
#[derive(PartialEq)]
pub enum StatusView {
    Full,
    Compact,
    Active,
}

pub fn unread(p: &V, t: &V) -> bool {
    !yes(&t["finished"]) && t["seen"].as_u64().unwrap_or(0) < p["revision"].as_u64().unwrap_or(0)
}
fn describe(p: &V, row: &V, state: &TaskState, view: &StatusView) -> App<String> {
    let t = &row["task"];
    let phase = phase(p, row, state)?;
    let mut bits = vec![string(&t["name"])];
    if unread(p, t) {
        bits.push("unread decisions")
    }
    bits.push(&phase);
    match view {
        StatusView::Compact | StatusView::Active => bits.push(string(&row["compact_pr"])),
        StatusView::Full => {
            bits.extend([
                string(&row["pr"]),
                string(&t["branch"]),
                string(&t["status"]),
            ]);
            if !yes(&t["root"]) && !yes(&t["finished"]) {
                bits.push(string(&t["prompt"]))
            }
        }
    }
    Ok(bits
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · "))
}

pub fn status(p: &V, view: StatusView) -> App<()> {
    let mut p = p.clone();
    let links = linear::Links::read(&p)?;
    let visibility = tags::Visibility::load()?;
    let parent_hidden = visibility.is_hidden(&tags::session(field(&p, "sid")?)?);
    let mut lines = vec![];
    for row in project_rows(&mut p)? {
        let state = TaskState::read(&p, &row)?;
        if view == StatusView::Active && state.inactive() {
            continue;
        }
        let prefix = if db::leader(&p)["id"] == row["task"]["id"] {
            "♛ Lead · "
        } else {
            ""
        };
        let badge = links.badge(&row["task"]);
        let next = priority::task(&row, &state);
        let hidden = visibility.task_hidden(&row["task"], &p, parent_hidden);
        let marker = if hidden {
            format!("{} ", attention::ICONS["hidden"])
        } else {
            String::new()
        };
        lines.push((
            next.list_key(hidden),
            format!(
                "{marker}{prefix}{badge}{}",
                describe(&p, &row, &state, &view)?
            ),
        ));
    }
    // Registry order is stable for tasks without dates in older projects.
    lines.sort_by_key(|(key, _)| *key);
    for (_, line) in lines {
        println!("{line}");
    }
    Ok(())
}

pub fn launcher(label: &str) -> bool {
    label == "🚀"
        || label
            .split_once(" · ")
            .is_some_and(|(n, name)| name == "🚀" && n.bytes().all(|b| b.is_ascii_digit()))
}

pub fn all(picker: bool) -> App<Vec<V>> {
    let mut data = sessions(picker)?;
    let _ = routing::all(&mut data, true);
    let _ = delivery::expire();
    let registry = db::data()?;
    let mut rows = vec![];
    let caller = block();
    for mut s in std::mem::take(array_mut(&mut data)?) {
        let sid = field(&s, "session_id")?.to_owned();
        let label = clean(string(&s["label"]).split("  ⟦").next().unwrap_or_default());
        if !picker && launcher(&label) {
            continue;
        }
        let mut p = db::lookup(&registry, &sid).clone();
        let panes = list(&s["panes"]);
        // Ambiguity must be persisted before removing our own pane from a view.
        if yes(&p) && !panes.is_empty() {
            let _ = db::remember(&mut p, panes);
        }
        let mut visible: Vec<_> = panes
            .iter()
            .filter(|v| v["id"] != caller)
            .cloned()
            .collect();
        if visible.len() != panes.len() && !visible.iter().any(|v| yes(&v["selected"])) {
            if let Some(id) = best(&visible).map(|v| v["id"].clone()) {
                for v in &mut visible {
                    v["selected"] = json!(v["id"] == id)
                }
            }
        }
        let pane = visible
            .iter()
            .find(|v| yes(&v["selected"]))
            .unwrap_or(&V::Null);
        let repo = if picker || yes(&p) {
            None
        } else {
            repositories::resolve(string(&pane["cwd"]))
        };
        let tags = tags::session(&sid)?;
        pane_info(&mut s, pane);
        extend(
            &mut s,
            json!({"label":label,"group":tags.first().map(String::as_str).unwrap_or_default(),"tags":tags,"repo":repo,"panes":visible}),
        );
        if yes(&p) {
            let _ = sync_tabs(&p, list(&s["panes"]));
            let links = linear::Links::read(&p)?;
            let mut children = vec![];
            for t in list(&p["tasks"]).iter().filter(|t| yes(&t["window"])) {
                let mut row = task_row(&s, t, &p)?;
                if yes(&row["panes"]) {
                    if links.any() {
                        row["linear_badge"] = json!(links.badge(t));
                    }
                    children.push(row)
                }
            }
            index::order(&mut children, false);
            // Each canonical PR carries its winning owner's freshness.
            // The project-wide stale flag also includes superseded snapshots.
            let mut prs = pr_cache::project(&p)?["prs"].take();
            priority::mark_fixes(array_mut(&mut prs)?, &p, &children);
            let alert = list(&prs).iter().any(|pr| pulls::alerts(pr).attention);
            let prefix = pulls::aggregate(list(&prs), false).review_prefix();
            let pr = if alert {
                format!("{prefix}PR alert")
            } else {
                prefix.trim_end().to_owned()
            };
            extend(
                &mut s,
                json!({"project":p,"children":children,"snapshot":{"prs":prs},"repo":p["repo"],"alert":alert,"pr":pr,"compact_pr":pr}),
            );
        } else {
            snapshot_label(&mut s, &sid, &V::Null)?
        }
        rows.push(s);
    }
    index::order(&mut rows, false);
    Ok(rows)
}
