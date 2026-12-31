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
    let Some(choice) = choose(
        usage::Action::PickBring,
        &labels,
        "Add existing session",
        None,
    )?
    else {
        return Err(terminal::CANCELLED.into());
    };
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

fn claim(p: &V, t: &V, complete: bool) -> App<()> {
    let pid = field(p, "id")?;
    let name = field(t, "name")?;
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
        let candidates = list(&p["tasks"])
            .iter()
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
        let Some(name) = choose(
            usage::Action::PickClaim,
            &names,
            &format!("Claim {name} for"),
            None,
        )?
        else {
            return Err(terminal::CANCELLED.into());
        };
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
        db::change_claim(current, index, &actor, action)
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
        db::record(p, &format!("Cancelled {name}"))
    })
}

fn open(p: &V, row: &V, client: &str) -> App<()> {
    let sid = field(p, "sid")?;
    let wid = field(&row["task"], "window")?;
    navigation::select_window(sid, wid, Some(client))?;
    visit(sid, wid, string(&row["block"]));
    Ok(())
}

pub(super) fn open_owner(s: &Snapshot, pr: &V, client: &str) -> App<()> {
    let owners = s
        .rows
        .iter()
        .chain(&s.hidden)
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
            let Some(name) = choose(
                usage::Action::PickOwner,
                &names,
                &format!("Task tab for #{}", pulls::number(pr)),
                None,
            )?
            else {
                return Err(terminal::CANCELLED.into());
            };
            many.iter()
                .find(|r| r["task"]["name"] == name)
                .ok_or("Unknown task")?
        }
    };
    open(&s.p, selected, client)
}

pub(super) fn perform(p: &V, row: &V, action: usage::Action, client: &str) -> App<String> {
    let (pid, sid, source) = (field(p, "id")?, field(p, "sid")?, string(&p["overview"]));
    let t = &row["task"];
    use usage::Action;
    match action {
        Action::Visibility => tags::filter_project(p)?,
        Action::Lead => return roles::choose_lead(p, row, client),
        Action::New | Action::Plan => {
            print!("\x1b[2J\x1b[H");
            return tasks::ask_task(
                p,
                action == Action::Plan,
                false,
                source,
                false,
                Some(client),
            );
        }
        Action::Launch => {
            let names = ask("Launch tasks (space separated names) › ")?;
            if names.trim().is_empty() {
                return Err(terminal::CANCELLED.into());
            }
            for name in names.split_whitespace() {
                tasks::launch(pid, name, false, source, Some(client))?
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
        Action::Pulls => attention::open(field(row, "key")?, &V::Null)?,
        _ if !yes(t) || yes(&t["finished"]) => return Err("Select an unfinished task".into()),
        Action::Claim | Action::Release | Action::Complete => {
            claim(p, t, action == Action::Complete)?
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
                tasks::launch(pid, field(t, "id")?, true, source, Some(client))?
            } else {
                return Err(terminal::CANCELLED.into());
            }
        }
        _ => return Err("Unavailable task action".into()),
    }
    Ok(String::new())
}
