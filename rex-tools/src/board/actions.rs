use super::*;
use terminal::{ask, choose};

fn bring(pid: &str) -> App<()> {
    let mut choices = vec![];
    for s in session_rows::all(false)?
        .iter()
        .filter(|s| !yes(&s["project"]))
    {
        for pane in list(&s["panes"]).iter().filter(|v| yes(&v["codex"])) {
            let label = format!("{}  {}", string(&s["label"]), field(pane, "window")?);
            if !choices.iter().any(|(text, _)| *text == label) {
                choices.push((label, pane.clone()))
            }
        }
    }
    let labels = choices.iter().map(|(s, _)| s.clone()).collect::<Vec<_>>();
    let choice = choose(
        usage::Action::PickBring,
        &labels,
        "Add existing session",
        None,
    )?;
    let (_, pane) = choices
        .iter()
        .find(|(s, _)| *s == choice)
        .ok_or("Invalid selection")?;
    membership::transfer(
        pid,
        field(pane, "session_id")?,
        field(pane, "window")?,
        None,
        string(&pane["title"]),
    )
}

fn claim(snapshot: &Snapshot, t: &V, complete: bool, tree: bool) -> App<String> {
    let p = &snapshot.p;
    let pid = field(p, "id")?;
    let name = field(t, "name")?;
    if tree {
        println!("Reserve unfinished prerequisites and {name} for one owner. Complete each in order.\n{}",dependencies::inspect(list(&p["tasks"]),t)?);
    }
    let (action, actor) = if let Some(actor) = t["claimed_by"].as_str() {
        let owner = field(db::task(p, actor)?, "name")?;
        let (label, action) = if complete {
            ("Complete", "complete")
        } else {
            ("Release", "release")
        };
        if ask(&format!("{label} {name} claimed by {owner}? [y/N] "))? != "y" {
            return Err(terminal::CANCELLED.into());
        }
        (action, actor.to_owned())
    } else {
        let tabs = windows(field(p, "sid")?)?;
        let candidates = snapshot
            .rows
            .iter()
            .map(|r| &r["task"])
            .filter(|a| !yes(&a["finished"]) && tabs.get(string(&a["window"])).is_some())
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return Err("Open a task first".into());
        }
        let names = candidates
            .iter()
            .map(|a| {
                let name = string(&a["name"]);
                if yes(&a["tab"]) {
                    format!("{} · {name}", string(&a["tab"]))
                } else {
                    name.into()
                }
            })
            .collect::<Vec<_>>();
        let name = choose(
            usage::Action::PickClaim,
            &names,
            &format!("Claim {name} for"),
            None,
        )?;
        let i = names
            .iter()
            .position(|n| *n == name)
            .ok_or("Unknown task")?;
        ("claim", field(candidates[i], "id")?.to_owned())
    };
    db::edit(|data| {
        let current = db::current(data, pid)?;
        let index = db::index(current, field(t, "id")?)?;
        let actor = db::task(current, &actor)?.clone();
        if action == "claim"
            && windows(field(current, "sid")?)?
                .get(string(&actor["window"]))
                .is_none()
        {
            return Err("Owner tab closed".into());
        }
        if tree {
            let previous = dependencies::waiting(list(&p["tasks"]), t)?;
            let latest = dependencies::waiting(list(&current["tasks"]), &current["tasks"][index])?;
            if latest
                .iter()
                .map(|a| &a["id"])
                .ne(previous.iter().map(|a| &a["id"]))
            {
                return Err("Dependencies changed. Refresh first".into());
            }
            return dependencies::claim_tree(current, index, &actor);
        }
        db::change_claim(current, index, &actor, action)?;
        Ok(String::new())
    })
}

fn cancel(pid: &str, t: &V) -> App<()> {
    let name = field(t, "name")?;
    if ask(&format!("Cancel {name}? [y/N] "))? != "y" {
        return Err(terminal::CANCELLED.into());
    }
    db::edit(|data| {
        let p = db::current(data, pid)?;
        let i = db::index(p, field(t, "id")?)?;
        let live = &p["tasks"][i];
        db::unclaimed(p, live)?;
        if list(&p["tasks"])
            .iter()
            .any(|a| list(&a["after"]).contains(&t["id"]) && !yes(&a["finished"]))
        {
            return Err("Other plans depend on this task".into());
        }
        if yes(&live["root"]) || yes(&live["finished"]) {
            return Err("Plan changed".into());
        }
        p["tasks"][i]["finished"] = json!("cancelled");
        db::task_event(p, i, &format!("Cancelled {name}"))
    })
}

fn open(p: &V, row: &V, client: &str) -> App<()> {
    let sid = field(p, "sid")?;
    let wid = field(&row["task"], "window")?;
    navigation::select_window(sid, wid, Some(client))?;
    visit(sid, wid, string(&row["block"]));
    Ok(())
}

pub(super) fn open_owner(p: &V, rows: &[V], pr: &V, client: &str) -> App<()> {
    let owners = rows
        .iter()
        .filter(|r| {
            list(&pr["tasks"]).contains(&r["task"]["name"])
                && yes(&r["panes"])
                && !yes(&r["task"]["finished"])
        })
        .collect::<Vec<_>>();
    let selected = match owners.as_slice() {
        [] => return Err("No open task tab for this PR".into()),
        [one] => one,
        many => {
            let names = many
                .iter()
                .map(|r| string(&r["task"]["name"]).to_owned())
                .collect::<Vec<_>>();
            let name = choose(
                usage::Action::PickOwner,
                &names,
                &format!("Task tab for #{}", pulls::number(pr)),
                None,
            )?;
            many.iter()
                .find(|r| r["task"]["name"] == name)
                .ok_or("Unknown task")?
        }
    };
    open(p, selected, client)
}

pub(super) fn perform(
    snapshot: &Snapshot,
    row: &V,
    action: usage::Action,
    client: &str,
) -> App<String> {
    let p = &snapshot.p;
    let (pid, sid, source) = (field(p, "id")?, field(p, "sid")?, string(&p["overview"]));
    let t = &row["task"];
    use usage::Action;
    match action {
        Action::LinearScope => {
            linear::scope(p)?;
            return Ok("Updated Linear scope".into());
        }
        Action::LinearPush => return linear::push(p, t, draw::label(t)),
        Action::LinearUnlink => {
            linear::unlink(p, t)?;
            return Ok("Unlinked locally".into());
        }
        Action::LinearOpen => linear::Links::read(p)?
            .issue(t)
            .ok_or("Unavailable")?
            .open()?,
        Action::Visibility => tags::filter_project(p)?,
        Action::Lead => return roles::choose_lead(p, row, client),
        Action::Launch => {
            let names = ask("Launch tasks (space separated names) › ")?;
            if names.trim().is_empty() {
                return Err(terminal::CANCELLED.into());
            }
            for name in names.split_whitespace() {
                tasks::launch(
                    pid,
                    name,
                    false,
                    source,
                    Some(client),
                    dependencies::Start::Normal,
                )?
            }
        }
        Action::Edit => tasks::editor(p)?,
        Action::Bring => bring(pid)?,
        Action::Decide => {
            let line = ask("Decision › ")?;
            let text = line.trim();
            if text.is_empty() {
                return Err(terminal::CANCELLED.into());
            }
            db::edit(|data| {
                let project = db::current(data, pid)?;
                if project["sid"] != sid || project["overview"] != p["overview"] {
                    return Err("Project changed. Reopen Overview.".into());
                }
                db::decide(project, text, None)
            })?;
        }
        Action::Pulls => attention::open(field(row, "key")?, &V::Null, &snapshot.rows)?,
        _ if !yes(t) || yes(&t["finished"]) => return Err("Select an unfinished task".into()),
        Action::EditDependencies => {
            match dependencies::inspect(list(&p["tasks"]), t) {
                Ok(report) => println!("{report}"),
                Err(error) => println!("{} · {error}", field(t, "name")?),
            }
            let names = ask(
                "Replace direct prerequisites (names, ready:NAME, - clears, Enter cancels) › ",
            )?;
            let names = names.trim();
            if names.is_empty() {
                return Err(terminal::CANCELLED.into());
            }
            let after = if names == "-" {
                vec![]
            } else {
                names.split_whitespace().collect()
            };
            dependencies::replace(pid, field(t, "id")?, &after, Some(t))?;
            return Ok("Updated dependencies".into());
        }
        Action::Blocked => {
            return Ok(format!(
                "Waiting for {} · T dependencies",
                project::blockers(list(&p["tasks"]), t).join(", ")
            ))
        }
        Action::OverrideLaunch => {
            let mode = dependencies::Start::Override;
            let approved = dependencies::waiting(list(&p["tasks"]), t)?
                .into_iter()
                .map(TaskId::read)
                .collect::<App<Vec<_>>>()?;
            let message = mode.check(list(&p["tasks"]), t)?.ok_or("No blockers")?;
            if ask(&format!(
                "{message} · keep dependencies · launch now? [y/N] "
            ))? != "y"
            {
                return Err(terminal::CANCELLED.into());
            }
            tasks::launch(
                pid,
                field(t, "id")?,
                true,
                source,
                Some(client),
                dependencies::Start::Confirmed(&approved),
            )?;
            return Ok(message);
        }
        Action::ClaimTree | Action::Claim | Action::Release | Action::Complete => {
            return claim(
                snapshot,
                t,
                action == Action::Complete,
                action == Action::ClaimTree,
            )
        }
        Action::Revise => {
            let old = field(t, "prompt")?;
            let text = ask(&format!("Planned prompt [{old}] › "))?;
            let base = ask(&format!("Git base [{}] › ", field(t, "base")?))?;
            tasks::revise(
                pid,
                field(t, "id")?,
                if text.trim().is_empty() {
                    old
                } else {
                    text.trim()
                },
                base.trim(),
            )?
        }
        Action::Agent => return roles::choose_agent(p, t),
        Action::Diff => diff::view(field(t, "root")?, field(row, "key")?)?,
        Action::Detach => {
            if ask(&format!(
                "Move {} to its own session? [y/N] ",
                field(t, "name")?
            ))? == "y"
            {
                membership::detach(pid, field(t, "id")?)?
            } else {
                return Err(terminal::CANCELLED.into());
            }
        }
        Action::Ready => db::edit(|data| {
            let p = db::current(data, pid)?;
            db::ready(p, db::index(p, field(t, "id")?)?)
        })?,
        Action::CancelPlan => cancel(pid, t)?,
        Action::Open => open(p, row, client)?,
        Action::Start | Action::Restart => {
            if !yes(&t["root"])
                || !ask(&format!(
                    "Start {} with a fresh Codex thread? [Y/n] ",
                    field(t, "name")?
                ))?
                .eq_ignore_ascii_case("n")
            {
                tasks::launch(
                    pid,
                    field(t, "id")?,
                    true,
                    source,
                    Some(client),
                    dependencies::Start::Normal,
                )?
            } else {
                return Err(terminal::CANCELLED.into());
            }
        }
        _ => return Err("Unavailable task action".into()),
    }
    Ok(String::new())
}
