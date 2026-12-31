use super::*;

fn blockers<'a>(tasks: &'a [V], t: &V) -> Vec<&'a str> {
    tasks
        .iter()
        .filter(|x| {
            list(&t["after"]).contains(&x["id"]) && !yes(&x["ready"]) && x["finished"] != "finished"
        })
        .map(|x| string(&x["name"]))
        .collect()
}

fn label(tasks: &[V], t: &V) -> Result<String> {
    let id = &t["claimed_by"];
    if !yes(id) {
        return Ok(String::new());
    }
    let owner = tasks
        .iter()
        .find(|x| x["id"] == *id || x["name"] == *id)
        .ok_or_else(|| format!("Unknown task {}", string(id)))?;
    let verb = if yes(&t["finished"]) {
        "Completed"
    } else {
        "Claimed"
    };
    Ok(format!("{verb} by {}", string(&owner["name"])))
}

fn claim(tasks: &[V], t: &V, actor: &V, action: &str) -> Result<V> {
    if ["root", "window", "finished", "lead"]
        .iter()
        .any(|k| yes(&t[*k]))
    {
        return Err("Choose an unstarted non-lead plan".into());
    }
    let verb = if action == "claim" {
        if !yes(&actor["root"]) || !yes(&actor["window"]) || yes(&actor["finished"]) {
            return Err("Choose an open task".into());
        }
        if t["claimed_by"] == actor["id"] {
            return Ok(V::Null);
        }
        if yes(&t["claimed_by"]) {
            return Err(format!("{} · {}", string(&t["name"]), label(tasks, t)?));
        }
        let deps = blockers(tasks, t);
        if !deps.is_empty() {
            return Err(format!("Waiting for {}", deps.join(", ")));
        }
        if tasks
            .iter()
            .any(|x| x["repo"] == t["repo"] && x["base"] == t["branch"] && !yes(&x["finished"]))
        {
            return Err("Change stacked plans to use an existing branch first".into());
        }
        "claimed"
    } else if t["claimed_by"] != actor["id"] {
        return Err(format!("Only the claiming task can {action} this plan"));
    } else {
        match action {
            "release" => "released",
            "complete" => "completed",
            _ => return Err("Unknown claim action".into()),
        }
    };
    Ok(json!(format!(
        "{} · {verb} {}",
        string(&actor["name"]),
        string(&t["name"])
    )))
}

pub fn run(a: &V) -> Result<V> {
    let tasks = a["tasks"].as_array().ok_or("Missing tasks")?;
    let t = &a["task"];
    match string(&a["op"]) {
        "context" => context(a, tasks),
        "prompt" => Ok(prompt(a, t)),
        "propose" => propose(tasks, a),
        "blockers" => Ok(json!(blockers(tasks, t))),
        "label" => Ok(json!(label(tasks, t)?)),
        "claim" => claim(tasks, t, &a["actor"], string(&a["action"])),
        "outstanding" => Ok(V::Object(
            tasks
                .iter()
                .filter(|x| x["claimed_by"] == t["id"] && !yes(&x["finished"]))
                .map(|x| (string(&x["id"]).into(), x["name"].clone()))
                .collect(),
        )),
        "phase" => {
            let deps = blockers(tasks, t);
            Ok(if yes(&t["claimed_by"]) {
                json!(label(tasks, t)?)
            } else if yes(&t["finished"]) {
                t["finished"].clone()
            } else if yes(&a["state"]) {
                json!(format!(
                    "{}{}",
                    string(&a["state"]),
                    if yes(&t["ready"]) { " · Ready" } else { "" }
                ))
            } else if yes(&t["root"]) {
                json!("Closed")
            } else if deps.is_empty() {
                json!("Planned")
            } else {
                json!(format!("Wait for {}", deps.join(", ")))
            })
        }
        _ => Err("Unknown project operation".into()),
    }
}

fn propose(tasks: &[V], a: &V) -> Result<V> {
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

fn context(a: &V, tasks: &[V]) -> Result<V> {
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

fn prompt(a: &V, t: &V) -> V {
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
