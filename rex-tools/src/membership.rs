//! Promote a standalone session or move an existing tab. Never infer a task
//! from a display name. Task IDs and cached PR history survive the round trip.
use super::*;
use registry as db;
use std::path::Path;
use support::*;
use terminal::ask;

fn adopt(p: &mut V, sid: &str, wid: &str, cwd: &str, name: &str) -> App<usize> {
    let root = git(cwd, &["rev-parse", "--show-toplevel"])?;
    let branch = git(&root, &["branch", "--show-current"])?;
    if branch.is_empty() {
        return Err("Check out a branch first".into());
    }
    let i = db::propose(
        p,
        name,
        &format!("Continue {branch}"),
        &primary(&root)?,
        "HEAD",
        &[],
        false,
    )?;
    let task = &mut p["tasks"][i];
    extend(
        task,
        json!({"window":wid,"root":root,"branch":branch,"adopted":true}),
    );
    pr_cache::migrate(sid, &db::cache_id(task)?)?;
    Ok(i)
}

pub fn promote(here: &V, name: Option<&str>) -> App<V> {
    let (sid, wid) = (field(here, "session_id")?, field(here, "window_id")?);
    let info = rex_json(&["session", "inspect", sid, "--json"])?;
    let label = field(&info, "label")?
        .split("  ⟦")
        .next()
        .unwrap_or_default();
    let label = label
        .split_once(" · ")
        .filter(|(n, _)| n.bytes().all(|b| b.is_ascii_digit()))
        .map(|(_, name)| name)
        .unwrap_or(label);
    if label == "🚀" {
        return Err("Open a task before promoting it".into());
    }
    let input = match name {
        Some(name) => name.to_owned(),
        None => ask(&format!("Project name [{label}] › "))?,
    };
    let name = if input.trim().is_empty() {
        label
    } else {
        input.trim()
    };
    if !db::valid_name(name) {
        return Err("Choose a project name in an unassigned session".into());
    }
    let note = if terminal::stdin_is_terminal() {
        println!(
            "Codex will summarize recent user messages, final replies, Git state and your notes."
        );
        ask("Extra context (optional, Esc cancels) › ")?
    } else {
        String::new()
    };
    let root = git(".", &["rev-parse", "--show-toplevel"])?;
    let branch = git(&root, &["branch", "--show-current"])?;
    let source = json!({"window":wid,"name":label,"root":root,"branch":branch});
    let summary = handoff::generate(&json!({"sid":sid,"name":name}), &source, note.trim())?;
    let current = identity()?;
    if current["session_id"] != sid
        || current["window_id"] != wid
        || git(&root, &["branch", "--show-current"])? != branch
    {
        return Err("Task changed during handoff. Reopen Overview.".into());
    }
    let slug = tasks::slug(label.rsplit('/').next().unwrap_or(label));
    let p = db::edit(|data| {
        let pid = db::create(data, sid, name, &primary(".")?)?;
        let p = db::current(data, &pid)?;
        let i = adopt(p, sid, wid, ".", &slug)?;
        if let Ok(panes) = panes(sid, "") {
            roles::move_target(&mut p["tasks"][i], panes);
        }
        p["handoff"] = json!(summary);
        db::task_event(p, i, "Created project handoff")?;
        Ok(p.clone())
    })?;
    rex(&["window", "rename", "-s", sid, wid, &slug])?;
    rex(&["session", "rename", sid, name])?;
    Ok(p)
}

fn single_window(sid: &str) -> App<String> {
    let tabs = windows(sid)?;
    let ids = tabs.as_object().unwrap().keys().collect::<Vec<_>>();
    let [one] = ids.as_slice() else {
        return Err("Expected one placeholder tab".into());
    };
    Ok((*one).clone())
}

pub fn restore(pid: &str) -> App<()> {
    let (sid, wid) = db::edit(|data| {
        let p = db::current(data, pid)?;
        let live = rex_json(&["ls", "--json"])?;
        if live["sessions"]
            .as_array()
            .ok_or("No session list")?
            .iter()
            .any(|s| s["session_id"] == p["sid"])
        {
            return Err("Project session is still open".into());
        }
        let sid = rex(&[
            "new",
            field(p, "name")?,
            "--window",
            "Overview",
            "-c",
            field(p, "repo")?,
            "--shell=none",
            "--",
            &executable()?.to_string_lossy(),
            "project",
            "board",
        ])?;
        let wid = single_window(&sid)?;
        p["sid"] = json!(sid);
        p["overview"] = json!(wid);
        for t in array_mut(&mut p["tasks"])? {
            remove(t, "window")
        }
        Ok((sid, wid))
    })?;
    navigation::select_window(&sid, &wid, None)
}

fn source_checkout(t: &V, snapshot: &V, wid: &str) -> App<String> {
    let mut matches = vec![];
    for v in list(snapshot).iter().filter(|p| yes(&p["codex"])) {
        if v["window"] != wid {
            return Err("Bring a standalone session with only one Codex task".into());
        }
        matches.push(v.clone());
    }
    let pane = if !t.is_null() && matches.len() > 1 {
        routing::annotate(matches.iter_mut(), false)?;
        let mut old = t.clone();
        old["window"] = json!(wid);
        routing::main_pane(&old, &matches)
    } else {
        if matches.len() > 1 {
            let mut paths = std::collections::HashSet::new();
            for v in matches.iter().filter(|v| yes(&v["cwd"])) {
                paths.insert(git(field(v, "cwd")?, &["rev-parse", "--show-toplevel"])?);
            }
            if paths.len() > 1 {
                return Err(
                    "Codex panes use different checkouts. Select a single task to import.".into(),
                );
            }
        }
        matches.first()
    };
    let cwd = pane
        .and_then(|p| p["cwd"].as_str())
        .filter(|s| !s.is_empty())
        .ok_or("Select a live Codex task")?;
    git(cwd, &["rev-parse", "--show-toplevel"])
}

pub fn transfer(pid: &str, sid: &str, wid: &str, name: Option<&str>, title: &str) -> App<()> {
    let (to, t, address) = db::edit(|data| {
        if yes(db::lookup(data, sid)) {
            return Err("Choose a standalone task".into());
        }
        let p = db::current(data, pid)?;
        let snapshot = panes(sid, "")?;
        let old = list(&p["tasks"])
            .iter()
            .find(|t| t["detached"] == sid && t["detached_window"] == wid)
            .unwrap_or(&V::Null);
        let root = source_checkout(old, &snapshot, wid)?;
        let tasks = list(&p["tasks"]);
        if tasks
            .iter()
            .any(|t| !yes(&t["finished"]) && t["root"] == root)
        {
            return Err("Worktree already in project".into());
        }
        let i = if let Some(i) = tasks
            .iter()
            .position(|t| t["detached"] == sid && t["root"] == root)
        {
            if tasks[i]["branch"] != git(&root, &["branch", "--show-current"])? {
                return Err("Detached task changed branch".into());
            }
            if yes(&tasks[i]["lead"]) && yes(db::leader(p)) {
                return Err("Project already has a lead".into());
            }
            let t = &mut p["tasks"][i];
            for key in ["detached", "detached_window", "finished", "tab"] {
                remove(t, key)
            }
            t["window"] = json!(wid);
            pr_cache::migrate(sid, &db::cache_id(t)?)?;
            i
        } else {
            let name = if let Some(name) = name {
                name.to_owned()
            } else {
                let text = if title.is_empty() {
                    git(&root, &["branch", "--show-current"])?
                } else {
                    title.to_owned()
                };
                tasks::auto_name(p, &text)
            };
            adopt(p, sid, wid, &root, &name)?
        };
        let to = field(p, "sid")?.to_owned();
        let t = &mut p["tasks"][i];
        let address = roles::move_target(t, snapshot);
        let name = field(t, "name")?.to_owned();
        rex(&["window", "move", "-s", sid, wid, "--to", &to, "--focus"])?;
        t["role_change"] = json!(format!("join-{}", uid()));
        let task = t.clone();
        db::task_event(p, i, &format!("Brought in {name}"))?;
        // An earlier departure may still have a deferred notice in a different project.
        for project in data.as_object_mut().unwrap().values_mut() {
            for other in array_mut(&mut project["tasks"])? {
                if other["detached"] == sid && other["detached_window"] == wid {
                    remove(other, "detached_window")
                }
            }
        }
        Ok((to, task, address))
    })?;
    roles::start_move(pid, &t, address)?;
    let name = field(&t, "name")?;
    if rex(&[
        "do",
        "-s",
        &to,
        &script("project-cleanup.lua"),
        &format!("source={sid}"),
    ])
    .is_err()
    {
        db::edit(|data| {
            db::record(
                db::current(data, pid)?,
                &format!("{name} · Could not confirm source session cleanup"),
            )
        })?;
    }
    rex(&["window", "rename", "-s", &to, wid, name])?;
    Ok(())
}

pub fn detach(pid: &str, name: &str) -> App<()> {
    let (task, placeholder, address) = db::edit(|data| {
        let p = db::current(data, pid)?;
        let i = db::index(p, name)?;
        let t = &p["tasks"][i];
        if list(&p["tasks"]).iter().any(|other| {
            list(&other["after"]).contains(&t["id"])
                && !yes(&other["finished"])
                && (!project::ready(t)
                    || dependencies::Gate::read(other, TaskId(string(&t["id"])))
                        == dependencies::Gate::Finish)
        }) {
            return Err(
                "Resolve finish dependencies or mark early handoffs ready before detaching".into(),
            );
        }
        let sid = field(p, "sid")?.to_owned();
        let wid = string(&t["window"]).to_owned();
        if windows(&sid)?.get(&wid).is_none() {
            return Err("Open task before detaching".into());
        }
        let t = &mut p["tasks"][i];
        let address = panes(&sid, "")
            .ok()
            .and_then(|panes| roles::move_target(t, panes));
        let repo = field(t, "repo")?;
        let base = Path::new(repo)
            .file_name()
            .ok_or("Missing repository")?
            .to_string_lossy();
        let dest = rex(&[
            "new",
            &format!("{base}/{}", field(t, "name")?),
            "-c",
            repo,
            "--shell=none",
            "--",
            "/bin/sleep",
            "30",
        ])?;
        let placeholder = single_window(&dest)?;
        pr_cache::migrate(&db::cache_id(t)?, &dest)?;
        rex(&["window", "move", "-s", &sid, &wid, "--to", &dest, "--focus"])?;
        let owner = t.clone();
        for key in db::outstanding(p, &owner).as_object().unwrap().keys() {
            db::change_claim(p, db::index(p, key)?, &owner, "release")?;
        }
        let t = &mut p["tasks"][i];
        extend(
            t,
            json!({"finished":"detached","detached":dest,"lead":false,"detached_window":wid}),
        );
        for key in ["role_change", "role_notice", "window"] {
            remove(t, key)
        }
        let task = t.clone();
        db::task_event(p, i, &format!("Detached {name}"))?;
        Ok((task, placeholder, address))
    })?;
    roles::start_move(pid, &task, address)?;
    let sid = field(&task, "detached")?;
    rex(&["window", "close", "-s", sid, &placeholder])?;
    rex(&[
        "window",
        "rename",
        "-s",
        sid,
        field(&task, "detached_window")?,
        field(&task, "name")?,
    ])?;
    Ok(())
}
