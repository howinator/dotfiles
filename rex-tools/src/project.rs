use super::*;

pub fn blockers<'a>(tasks: &'a [V], t: &V) -> Vec<&'a str> {
    tasks
        .iter()
        .filter(|x| {
            list(&t["after"]).contains(&x["id"]) && !yes(&x["ready"]) && x["finished"] != "finished"
        })
        .map(|x| string(&x["name"]))
        .collect()
}

pub fn label(tasks: &[V], t: &V) -> Result<String> {
    let id = &t["claimed_by"];
    if !yes(id) {
        return Ok(String::new());
    }
    owner_label(tasks, TaskId(string(id)), yes(&t["finished"]))
}
pub fn owner_label(tasks: &[V], TaskId(id): TaskId<'_>, finished: bool) -> Result<String> {
    let owner = tasks
        .iter()
        .find(|x| x["id"] == id || x["name"] == id)
        .ok_or_else(|| format!("Unknown task {id}"))?;
    let verb = if finished { "Completed" } else { "Claimed" };
    Ok(format!("{verb} by {}", string(&owner["name"])))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Claim {
    Assign,
    Release,
    Complete,
}
impl TryFrom<&str> for Claim {
    type Error = String;
    fn try_from(action: &str) -> Result<Self> {
        match action {
            "claim" => Ok(Self::Assign),
            "release" => Ok(Self::Release),
            "complete" => Ok(Self::Complete),
            _ => Err("Unknown claim action".into()),
        }
    }
}
pub(super) struct ClaimChange<'a> {
    pub action: Claim,
    pub owner: TaskId<'a>,
    pub message: String,
}
pub(super) fn claim<'a>(
    tasks: &[V],
    t: &V,
    actor: &'a V,
    action: &str,
) -> support::App<Option<ClaimChange<'a>>> {
    use session_rows::TaskState::*;
    if yes(&t["lead"]) || yes(&t["window"]) || yes(&t["root"]) {
        return Err("Choose an unstarted non-lead plan".into());
    }
    let change = Claim::try_from(action)?;
    let owner = TaskId::read(actor)?;
    if change == Claim::Assign
        && (!yes(&actor["root"]) || !yes(&actor["window"]) || yes(&actor["finished"]))
    {
        return Err("Choose an open task".into());
    }
    let state = session_rows::TaskState::resolve(tasks, t, false, || None)?;
    let verb = match state {
        Completed(_) | Finished(_) | Cancelled | Running { .. } | Closed => {
            return Err("Choose an unstarted non-lead plan".into())
        }
        Claimed(id) if id == owner => match change {
            Claim::Assign => return Ok(None),
            Claim::Release => "released",
            Claim::Complete => "completed",
        },
        Planned | Claimed(_) | Waiting(_) => match change {
            Claim::Release | Claim::Complete => {
                return Err(format!("Only the claiming task can {action} this plan").into())
            }
            Claim::Assign => {
                if yes(&t["claimed_by"]) {
                    return Err(format!("{} · {}", string(&t["name"]), label(tasks, t)?).into());
                }
                state.ensure_launchable()?;
                if tasks.iter().any(|x| {
                    x["repo"] == t["repo"] && x["base"] == t["branch"] && !yes(&x["finished"])
                }) {
                    return Err("Change stacked plans to use an existing branch first".into());
                }
                "claimed"
            }
        },
    };
    Ok(Some(ClaimChange {
        action: change,
        owner,
        message: format!("{} · {verb} {}", string(&actor["name"]), string(&t["name"])),
    }))
}

pub fn propose(tasks: &[V], a: &V) -> Result<V> {
    let name = string(&a["name"]);
    let word = |c: char| c.is_alphanumeric() || c == '_';
    if !name.starts_with(word)
        || name.chars().count() > 60
        || !name.chars().all(|c| word(c) || c == '.' || c == '-')
        || string(&a["prompt"]).trim().is_empty()
    {
        return Err("Use a short task slug and a nonempty prompt".into());
    }
    let find = |key: &V| tasks.iter().find(|t| t["name"] == *key || t["id"] == *key);
    if find(&a["name"]).is_some() {
        return Err("Task name already used".into());
    }
    if yes(&a["lead"])
        && tasks
            .iter()
            .any(|t| yes(&t["lead"]) && !yes(&t["finished"]))
    {
        return Err("A lead already exists".into());
    }
    for t in tasks {
        if t["repo"] == a["repo"] && t["branch"] == a["base"] && yes(&t["claimed_by"]) {
            return Err(format!("{} · {}", string(&t["name"]), label(tasks, t)?));
        }
    }
    let mut deps = vec![];
    for dep in list(&a["after"]) {
        let t = find(dep).ok_or_else(|| format!("Unknown task {}", string(dep)))?;
        deps.push(&t["id"]);
    }
    let suffix = string(&a["id"]).get(..6).ok_or("Invalid task ID")?;
    Ok(
        json!({"id":a["id"],"name":name,"prompt":a["prompt"],"repo":a["repo"],
        "base":a["base"],"after":deps,"branch":format!("{name}-{suffix}"),"lead":a["lead"],"seen":0}),
    )
}

pub(super) fn context(a: &V, tasks: &[V]) -> Result<V> {
    let p = &a["project"];
    let mut parts = vec![
        string(&p["name"]).to_owned(),
        string(&a["brief"]).to_owned(),
        "Decisions".into(),
        string(&a["decisions"]).to_owned(),
    ];
    if yes(&p["handoff"]) {
        parts.extend(["Project handoff".into(), string(&p["handoff"]).to_owned()])
    }
    let leader = tasks
        .iter()
        .find(|t| yes(&t["lead"]) && !yes(&t["finished"]));
    let name = leader.map(|t| string(&t["name"])).unwrap_or("none");
    parts.extend([format!("Project lead: {name}"), "Tasks".into()]);
    for t in tasks {
        let state = t
            .get("finished")
            .or_else(|| t.get("status"))
            .unwrap_or(&t["prompt"]);
        let claim = label(tasks, t)?;
        parts.push(
            [
                string(&t["name"]),
                &claim,
                string(&t["branch"]),
                string(state),
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · "),
        );
    }
    Ok(json!(parts.join("\n")))
}

pub fn prompt(a: &V, t: &V) -> V {
    let mut notes = string(&a["notes"]).to_owned();
    let mut seen = if t["context"] == "none" {
        t["seen"].clone()
    } else {
        a["revision"].clone()
    };
    let handoff = string(&t["handoff"]);
    if !handoff.is_empty() {
        notes = format!("Task handoff\n{handoff}\n\n{notes}")
    }
    if notes.len() > 64000 {
        notes = format!("{handoff}\nLarge project. Read rex-project brief before starting.");
        seen = json!(0);
    }
    let text = format!(
        "{}\n\n{} Base ref is {}.\n\n{notes}",
        string(&t["prompt"]),
        string(&a["guide"]),
        string(&t["base"])
    );
    json!({"text":text,"seen":seen})
}

pub fn actions(tasks: &[V], row: &V, filters: bool) -> usage::Groups {
    use usage::Action;
    let mut selected = vec![];
    let mut planning = vec![
        Action::New.item("New task"),
        Action::Plan.item("Plan a task for later"),
    ];
    if tasks
        .iter()
        .any(|t| !yes(&t["root"]) && !yes(&t["claimed_by"]) && !yes(&t["finished"]))
    {
        planning.push(Action::Launch.item("Launch plans by name"))
    }
    let t = &row["task"];
    let panes = list(&row["panes"]);
    let codex = panes.iter().any(|p| yes(&p["codex"]));
    if !t.is_null() {
        selected.push(Action::Tags.item("Edit task tags"));
    }
    if !list(&row["snapshot"]["prs"]).is_empty() {
        selected.push(Action::Pulls.item("Task pull requests"))
    }
    if !t.is_null() && !yes(&t["finished"]) {
        let claimed = yes(&t["claimed_by"]);
        let started = yes(&t["root"]);
        let unblocked = blockers(tasks, t).is_empty();
        if claimed {
            selected.extend([
                Action::Release.item("Release claim"),
                Action::Complete.item("Complete claimed plan"),
            ])
        } else if !panes.is_empty() {
            selected.push(Action::Open.item("Open task"));
            if codex {
                selected.push(Action::Followup.item("Follow-up"))
            }
            if codex || yes(&t["main_agent"]) {
                selected.push(Action::Agent.item("Resume or change main agent"))
            }
            if yes(&t["ready"])
                || !tasks
                    .iter()
                    .any(|x| !yes(&x["finished"]) && list(&x["after"]).contains(&t["id"]))
            {
                selected.push(Action::Detach.item("Move to own session"))
            }
            selected.push(Action::Close.item("Review task closure"))
        } else if unblocked {
            selected.push(if started {
                Action::Restart.item("Restart task")
            } else {
                Action::Start.item("Start task")
            })
        }
        if started {
            selected.push(Action::Diff.item("View changes"));
            if !yes(&t["ready"]) {
                selected.push(Action::Ready.item("Mark ready for dependent tasks"))
            }
        } else if !claimed {
            if !yes(&t["lead"]) && unblocked {
                selected.push(Action::Claim.item("Claim for existing task"))
            }
            selected.extend([
                Action::Revise.item("Edit planned prompt and Git base"),
                Action::CancelPlan.item("Cancel plan"),
            ]);
        }
    }
    let mut project = vec![
        Action::ProjectPrs.item("Project pull requests"),
        Action::Details.item("Project details"),
        Action::Bring.item("Add existing session"),
    ];
    if filters {
        project.push(Action::Visibility.item("Hide or show tasks by tag"));
    }
    project.push(Action::Lead.item("Choose, create or remove a project lead"));
    [
        ("Selected task", selected),
        ("Planning", planning),
        ("Project", project),
        (
            "Overview",
            vec![
                Action::Refresh.item("Refresh checks"),
                Action::Quit.item("Close Overview"),
            ],
        ),
    ]
}
