use super::*;

// Only a persisted boolean can grant an early handoff. In particular, a
// malformed nonempty string such as "false" must never unblock a launch.
pub fn ready(task: &V) -> bool {
    task["ready"] == true
}

pub fn blockers<'a>(tasks: &'a [V], t: &V) -> Vec<&'a str> {
    match dependencies::waiting(tasks, t) {
        Ok(path) => path
            .into_iter()
            .map(|e| e["name"].as_str().unwrap_or("Unnamed prerequisite"))
            .collect(),
        Err(_) => vec!["invalid dependency graph (inspect deps)"],
    }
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
    mode: dependencies::Start,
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
            Claim::Assign => {
                if yes(&t["tree_root"]) && mode != dependencies::Start::Reserve {
                    dependencies::Start::Normal.check(tasks, t)?;
                }
                return Ok(None);
            }
            Claim::Release => "released",
            Claim::Complete => {
                if yes(&t["tree_root"]) {
                    dependencies::Start::Normal.check(tasks, t)?;
                }
                "completed"
            }
        },
        Planned | Claimed(_) | Waiting(_) => match change {
            Claim::Release | Claim::Complete => {
                return Err(format!("Only the claiming task can {action} this plan").into())
            }
            Claim::Assign => {
                if yes(&t["claimed_by"]) {
                    return Err(format!("{} · {}", string(&t["name"]), label(tasks, t)?).into());
                }
                mode.check(tasks, t)?;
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
    let suffix = string(&a["id"]).get(..6).ok_or("Invalid task ID")?;
    let mut task = json!({"id":a["id"],"name":name,"prompt":a["prompt"],"repo":a["repo"],
        "base":a["base"],"branch":format!("{name}-{suffix}"),"lead":a["lead"],"seen":0});
    let names = list(&a["after"]).iter().map(string).collect::<Vec<_>>();
    dependencies::set(tasks, &mut task, &names)?;
    Ok(task)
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

use session_rows::TaskState;

// Include hidden tasks. A filter must never unlock a detach or hide a launchable plan.
#[derive(Default)]
pub struct Planning {
    has_plans: bool,
    prerequisites: std::collections::HashSet<String>,
    strict: std::collections::HashSet<String>,
}

impl Planning {
    pub fn observe(&mut self, state: &TaskState<'_>, task: &V) {
        match state {
            TaskState::Planned | TaskState::Waiting(_) => self.has_plans = true,
            TaskState::Claimed(_) | TaskState::Running { .. } | TaskState::Closed => (),
            TaskState::Finished(_) | TaskState::Completed(_) | TaskState::Cancelled => return,
        }
        for id in list(&task["after"]).iter().filter_map(V::as_str) {
            self.prerequisites.insert(id.to_owned());
            if dependencies::Gate::read(task, TaskId(id)) == dependencies::Gate::Finish {
                self.strict.insert(id.to_owned());
            }
        }
    }
}

pub fn actions(p: &V, row: &V, plans: &Planning, filters: bool) -> support::App<usage::Groups> {
    use usage::Action;
    use TaskState::*;
    let mut selected = vec![];
    let mut planning = vec![
        Action::New.item("New task"),
        Action::Plan.item("Plan a task for later"),
    ];
    if plans.has_plans {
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
    if !t.is_null() {
        let worktree = |selected: &mut Vec<_>, ready: bool| {
            selected.push(Action::Diff.item("View changes"));
            if !ready {
                selected.push(Action::Ready.item("Mark ready for early handoffs"))
            }
        };
        let blocked = |items: &mut Vec<_>| {
            items.extend([
                Action::Blocked.item("Show blockers"),
                Action::OverrideLaunch.item("Override blockers for this start"),
            ])
        };
        let state = TaskState::read(p, row)?;
        match state {
            Completed(_) | Finished(_) | Cancelled => (),
            Claimed(_) => selected.extend([
                Action::Release.item("Release claim"),
                Action::Complete.item("Complete claimed plan"),
            ]),
            Planned | Waiting(_) => {
                if matches!(state, Planned) {
                    selected.push(Action::Start.item("Start task"));
                    if !yes(&t["lead"]) {
                        selected.push(Action::Claim.item("Claim for existing task"))
                    }
                } else {
                    blocked(&mut selected)
                }
                if !yes(&t["lead"]) {
                    selected.push(Action::ClaimTree.item("Reserve prerequisite tree for one task"))
                }
                selected.extend([
                    Action::Revise.item("Edit planned prompt and Git base"),
                    Action::CancelPlan.item("Cancel plan"),
                ]);
            }
            Closed => {
                if blockers(list(&p["tasks"]), t).is_empty() {
                    selected.push(Action::Restart.item("Restart task"))
                } else {
                    blocked(&mut selected)
                }
                worktree(&mut selected, project::ready(t));
            }
            Running { ready, .. } => {
                selected.push(Action::Open.item("Open task"));
                if codex {
                    selected.push(Action::Followup.item("Follow-up"))
                }
                if codex || yes(&t["main_agent"]) {
                    selected.push(Action::Agent.item("Resume or change main agent"))
                }
                if ready && !plans.strict.contains(TaskId::read(t)?.0)
                    || !plans.prerequisites.contains(TaskId::read(t)?.0)
                {
                    selected.push(Action::Detach.item("Move to own session"))
                }
                selected.push(Action::Close.item("Review task closure"));
                worktree(&mut selected, ready);
            }
        }
    }
    let mut project = vec![
        Action::Dependencies.item("Tasks and dependencies"),
        Action::ProjectPrs.item("Project pull requests"),
        Action::Details.item("Project details"),
        Action::Bring.item("Add existing session"),
    ];
    project.push(Action::LinearIssues.item("Browse Linear issues"));
    project.push(Action::LinearScope.item("Scope Linear to a project"));
    if !t.is_null() {
        use linear::Association;
        match Association::read(p, TaskId::read(t)?)? {
            Association::Local => selected.push(Action::LinearPush.item("Push task to Linear…")),
            Association::Pending(_) => {
                selected.push(Action::LinearPush.item("Check previous Linear push…"))
            }
            Association::Linked(_) => selected.extend([
                Action::LinearOpen.item("Open issue in Linear"),
                Action::LinearUnlink.item("Unlink Linear issue locally"),
            ]),
            Association::Unavailable(_) => {
                selected.push(Action::LinearUnlink.item("Unlink unavailable issue locally"))
            }
        }
    }
    if filters {
        project.push(Action::Visibility.item("Hide or show tasks by tag"));
    }
    project.push(Action::Lead.item("Choose, create or remove a project lead"));
    Ok([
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
    ])
}

#[test]
fn legacy_registry_keeps_hidden_labels_blockers_and_open_claims() {
    let project = json!({"hidden_labels":["beta","alpha"],"tasks":[
        {"id":"a","name":"Lead","labels":["Alpha","🐈"]},
        {"id":"b","name":"Build","claimed_by":"a","after":["a","c","d"]},
        {"id":"c","name":"Done","claimed_by":"a","finished":"finished"},
        {"id":"d","name":"Ready","ready":true}
    ]});
    let tasks = list(&project["tasks"]);
    assert_eq!(tags::labels(&project), ["Alpha", "beta", "🐈"]);
    assert_eq!(tags::suffix(&tasks[0]), "  [Alpha, 🐈]");
    assert_eq!(blockers(tasks, &tasks[1]), ["Lead"]);
    assert_eq!(
        registry::outstanding(&project, &tasks[0]),
        json!({"b":"Build"})
    );
}

#[test]
fn malformed_ready_cannot_authorize_a_handoff() {
    let plan = json!({"after":["a"]});
    for flag in [V::Null, json!("false"), json!(1), json!(false)] {
        let tasks = [json!({"id":"a","ready":flag,"name":"Build"})];
        assert_eq!(blockers(&tasks, &plan), ["Build"]);
    }
}
