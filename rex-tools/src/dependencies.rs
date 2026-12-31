//! Edges keep stable task IDs in "after". Only pre-policy records omit ready_after.
use super::*;
use support::{field, App};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Finish,
    Ready,
}
impl Gate {
    pub fn read(task: &V, id: TaskId) -> Self {
        match task.get("ready_after") {
            None => Self::Ready,
            Some(ids) if list(ids).iter().any(|v| v == id.0) => Self::Ready,
            Some(_) => Self::Finish,
        }
    }
    fn satisfied(self, t: &V) -> bool {
        t["finished"] == "finished"
            || match self {
                Self::Finish => false,
                Self::Ready => {
                    project::ready(t) && (!yes(&t["finished"]) || t["finished"] == "detached")
                }
            }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Finish => "finish",
            Self::Ready => "ready",
        }
    }
}

// Postorder gives a dependency-first work queue. Visit every incoming edge,
// even when two paths to the same prerequisite require different gates.
pub struct Path<'a> {
    pub task: &'a V,
    pub gate: Gate,
    pub direct: bool,
}
impl Path<'_> {
    pub fn blocked(&self) -> bool {
        !self.gate.satisfied(self.task)
    }
}
pub fn waiting<'a>(tasks: &'a [V], root: &V) -> Result<Vec<&'a V>> {
    Ok(walk(tasks, root)?
        .into_iter()
        .filter(|e| e.blocked())
        .map(|e| e.task)
        .collect())
}

pub fn walk<'a>(tasks: &'a [V], root: &V) -> Result<Vec<Path<'a>>> {
    fn visit<'a>(
        tasks: &'a [V],
        node: &V,
        stack: &mut Vec<String>,
        out: &mut Vec<Path<'a>>,
    ) -> Result<()> {
        if node.get("after").is_some_and(|after| !after.is_array()) {
            return Err("Invalid dependency list".into());
        }
        for value in list(&node["after"]) {
            let id = TaskId(value.as_str().ok_or("Invalid dependency")?);
            let t = tasks
                .iter()
                .find(|t| t["id"] == id.0)
                .ok_or_else(|| format!("Missing prerequisite {}", id.0))?;
            if stack.iter().any(|s| s == id.0) {
                return Err(format!("Dependency cycle through {}", string(&t["name"])));
            }
            let gate = Gate::read(node, id);
            let direct = stack.len() == 1;
            if let Some(old) = out.iter_mut().find(|e| &e.task["id"] == value) {
                old.direct |= direct;
                if gate == Gate::Finish {
                    old.gate = gate
                }
                continue;
            }
            stack.push(id.0.to_owned());
            visit(tasks, t, stack, out)?;
            stack.pop();
            out.push(Path {
                task: t,
                gate,
                direct,
            });
        }
        Ok(())
    }
    let mut out = vec![];
    visit(
        tasks,
        root,
        &mut vec![string(&root["id"]).to_owned()],
        &mut out,
    )?;
    Ok(out)
}

pub fn set(tasks: &[V], task: &mut V, names: &[&str]) -> Result<()> {
    let mut after = vec![];
    let mut early = vec![];
    for token in names {
        let (name, ready) = token
            .strip_prefix("ready:")
            .map_or((*token, false), |s| (s, true));
        if task["name"] == name || task["id"] == name {
            return Err("A task cannot depend on itself".into());
        }
        let dep = tasks
            .iter()
            .find(|t| t["id"] == name || t["name"] == name)
            .ok_or_else(|| format!("Unknown task {name}"))?;
        let id = TaskId::read(dep).map_err(|e| e.to_string())?;
        if after.contains(&id) {
            return Err(format!("Duplicate prerequisite {name}"));
        }
        after.push(id);
        if ready {
            early.push(id)
        }
    }
    task["after"] = json!(after);
    task["ready_after"] = json!(early);
    walk(tasks, task)?;
    Ok(())
}

pub fn replace(pid: &str, name: &str, names: &[&str], expected: Option<&V>) -> App<()> {
    registry::edit(|data| {
        let p = registry::current(data, pid)?;
        let i = registry::index(p, name)?;
        let mut task = p["tasks"][i].clone();
        if yes(&task["finished"])
            || expected.is_some_and(|old| {
                old["after"] != task["after"] || old["ready_after"] != task["ready_after"]
            })
        {
            return Err("Task finished or dependencies changed. Refresh first".into());
        }
        set(list(&p["tasks"]), &mut task, names)?;
        let message = format!(
            "{} · prerequisites [{}]",
            field(&task, "name")?,
            names.join(", ")
        );
        p["tasks"][i] = task;
        registry::record(p, &message)
    })
}

pub fn describe(tasks: &[V], t: &V) -> App<String> {
    let status = if t["finished"] == "finished" && yes(&t["claimed_by"]) {
        project::label(tasks, t)?
    } else if yes(&t["finished"]) {
        field(t, "finished")?.into()
    } else if yes(&t["claimed_by"]) {
        project::label(tasks, t)?
    } else if project::ready(t) {
        "ready".into()
    } else if yes(&t["root"]) {
        "started".into()
    } else {
        "planned".into()
    };
    Ok(format!("{} · {status}", field(t, "name")?))
}

pub struct Line<'a> {
    pub task: &'a V,
    pub text: String,
    pub blocked: bool,
    pub unlocks: bool,
}
pub fn details<'a>(tasks: &'a [V], t: &V) -> App<Vec<Line<'a>>> {
    let mut rows = vec![];
    for edge in walk(tasks, t)? {
        let kind = if edge.direct { "direct" } else { "via" };
        let mark = if edge.blocked() { "BLOCK" } else { "met" };
        rows.push(Line {
            task: edge.task,
            blocked: edge.blocked(),
            unlocks: false,
            text: format!(
                "← {mark} · {kind} · {} · {}",
                edge.gate.label(),
                describe(tasks, edge.task)?
            ),
        });
    }
    for other in tasks {
        if !yes(&other["after"]) {
            continue;
        }
        let Ok(path) = walk(tasks, other) else {
            continue;
        };
        if let Some(edge) = path.iter().find(|e| e.task["id"] == t["id"]) {
            let kind = if edge.direct { "direct" } else { "via" };
            let count = path.iter().filter(|e| e.blocked()).count();
            let unlocks =
                count == 1 && edge.blocked() && !yes(&other["finished"]) && !yes(&other["root"]);
            let label = if unlocks { "unlocks" } else { "downstream" };
            let unit = if count == 1 { "blocker" } else { "blockers" };
            rows.push(Line {
                task: other,
                blocked: false,
                unlocks,
                text: format!(
                    "→ {label} · {kind} · {} · {count} {unit}",
                    describe(tasks, other)?
                ),
            });
        }
    }
    Ok(rows)
}

pub fn inspect(tasks: &[V], t: &V) -> App<String> {
    let mut lines = vec![describe(tasks, t)?];
    // Show the editable list separately. A stronger indirect path can mask a direct handoff.
    let mut direct = vec![];
    for value in list(&t["after"]) {
        let id = TaskId(value.as_str().ok_or("Invalid dependency")?);
        let prefix = match Gate::read(t, id) {
            Gate::Finish => "",
            Gate::Ready => "ready:",
        };
        let dep = tasks
            .iter()
            .find(|t| t["id"] == id.0)
            .ok_or_else(|| format!("Missing prerequisite {}", id.0))?;
        direct.push(format!("{prefix}{}", field(dep, "name")?));
    }
    if !direct.is_empty() {
        lines.push(format!("After  {}", direct.join(" ")))
    }

    if yes(&t["tree_root"]) && !yes(&t["finished"]) {
        lines.push(if project::blockers(tasks, t).is_empty() {
            "Can start".into()
        } else {
            "Reserved · wait for blockers".into()
        })
    }
    if let Some(reason) = t["dependency_override"].as_str() {
        lines.push(reason.into())
    }
    lines.extend(details(tasks, t)?.into_iter().map(|e| e.text));
    Ok(lines.join("\n"))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Start<'a> {
    Normal,
    Override,
    Confirmed(&'a [TaskId<'a>]),
    Reserve,
}
impl Start<'_> {
    pub fn check(self, tasks: &[V], task: &V) -> App<Option<String>> {
        let blockers = waiting(tasks, task)?;
        if let Self::Confirmed(ids) = self {
            let current = blockers
                .iter()
                .map(|t| TaskId::read(t))
                .collect::<App<Vec<_>>>()?;
            if ids != current {
                return Err("Blockers changed. Review the override again".into());
            }
        }
        let waiting = blockers
            .into_iter()
            .map(|t| field(t, "name"))
            .collect::<App<Vec<_>>>()?;
        if waiting.is_empty() {
            return Ok(None);
        }
        let names = waiting.join(", ");
        match self {
            Self::Normal => Err(format!("Waiting for {names} · inspect deps").into()),
            Self::Override | Self::Confirmed(_) => {
                let reason = format!(
                    "Override for {} only · bypassed {names}",
                    field(task, "name")?
                );
                Ok(Some(reason))
            }
            Self::Reserve => Ok(None),
        }
    }
}

// Validate the entire closure under the registry lock before emitting any claim events.
pub fn claim_tree(p: &mut V, index: usize, actor: &V) -> App<String> {
    let tasks = list(&p["tasks"]);
    let target = &tasks[index];
    let mut order = waiting(tasks, target)?;
    order.push(target);
    let mut queue = vec![];
    let mut pending = vec![];
    for plan in order {
        let name = field(plan, "name")?;
        let change = project::claim(tasks, plan, actor, "claim", Start::Reserve)
            .map_err(|e| format!("{name} · {e}"))?;
        // A retained ordinary claim still needs the completion guard. Keep the
        // original reservation when another tree shares this prerequisite.
        if change.is_some() || !yes(&plan["tree_root"]) {
            pending.push(registry::index(p, field(plan, "id")?)?)
        }
        let blockers = project::blockers(tasks, plan);
        let state = if blockers.is_empty() {
            "start".into()
        } else {
            format!("wait for {}", blockers.join(", "))
        };
        queue.push(format!("{name} ({state})"));
    }
    let msg = format!(
        "{} · tree in order · {}",
        field(actor, "name")?,
        queue.join(" → ")
    );
    for i in pending {
        p["tasks"][i]["claimed_by"] = actor["id"].clone();
        p["tasks"][i]["tree_root"] = p["tasks"][index]["id"].clone();
    }
    registry::record(p, &msg)?;
    p["claim_change"] = json!({"id":support::uid(),"message":msg});
    Ok(msg)
}

#[test]
fn only_successful_closure_satisfies_finish_edges() {
    let task = json!({"after":["a"],"ready_after":[]});
    let mut tasks = [json!({"id":"a","name":"Rust","ready":true})];
    for status in [
        V::Null,
        json!("cancelled"),
        json!("detached"),
        json!("other"),
    ] {
        tasks[0]["finished"] = status;
        assert!(Start::Normal.check(&tasks, &task).is_err());
    }
    tasks[0]["finished"] = json!("finished");
    assert!(Start::Normal.check(&tasks, &task).is_ok());
    tasks[0]["claimed_by"] = json!("owner");
    assert!(Start::Normal.check(&tasks, &task).is_ok());
    support::remove(&mut tasks[0], "finished");
    assert!(Start::Normal.check(&tasks, &task).is_err());
    assert!(Start::Confirmed(&[TaskId("different")])
        .check(&tasks, &task)
        .is_err());
}

#[test]
fn strict_path_wins_over_ready_in_either_order() {
    let tasks = json!([
        {"id":"a","name":"Rust","ready":true},
        {"id":"b","name":"Domain","after":["a"],"ready_after":[],"finished":"finished"},
        {"id":"c","name":"UI","after":["a"],"finished":"finished"}
    ]);
    let tasks = list(&tasks);
    for order in [["b", "c"], ["c", "b"]] {
        let task = json!({"after":order});
        assert_eq!(project::blockers(tasks, &task), ["Rust"]);
    }
    assert!(project::blockers(tasks, &tasks[2]).is_empty());
    for broken in [
        json!({"after":["missing"]}),
        json!({"after":[1]}),
        json!({"after":"bad"}),
    ] {
        assert!(Start::Override.check(tasks, &broken).is_err());
    }
}
