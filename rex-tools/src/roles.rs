//! Leadership and conversation selection. Notifications follow the original
//! address until it becomes idle. A replacement conversation is never eligible.
use super::*;
use registry as db;
use std::process::{Command, Stdio};
use std::time::Duration;
use support::*;
use terminal::{ask, choose};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub block: String,
    pub pid: u64,
    pub thread: String,
}
impl Address {
    fn new(p: &V) -> Option<Self> {
        Some(Self {
            block: field(p, "id").ok()?.to_owned(),
            pid: p["pid"].as_u64().filter(|i| *i > 0)?,
            thread: field(p, "thread").ok()?.to_owned(),
        })
    }
    fn spawn(&self, ProjectId(pid): ProjectId, TaskId(key): TaskId, change: &str) -> App<()> {
        let mut child = Command::new(executable()?)
            .args([
                "notify",
                pid,
                key,
                change,
                &self.block,
                &self.pid.to_string(),
                &self.thread,
            ])
            .current_dir(home())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

pub fn target(panes: &[V], t: &V) -> Option<Address> {
    Address::new(routing::main_pane(t, panes)?)
}
pub fn move_target(t: &mut V, mut panes: V) -> Option<Address> {
    let panes = panes.as_array_mut()?;
    routing::annotate(panes.iter_mut(), false).ok()?;
    let main = agents::reconcile_assignment(t, panes).persist();
    if !main.is_null() {
        t["main_agent"] = main
    }
    target(panes, t)
}

pub fn start_move(pid: &str, t: &V, address: Option<Address>) -> App<()> {
    let key = TaskId::read(t)?;
    let change = hooks::change(t);
    if address.is_some_and(|a| a.spawn(ProjectId(pid), key, &change).is_ok()) {
        return Ok(());
    }
    db::edit(|data| {
        let p = db::current(data, pid)?;
        if hooks::change(db::task(p, key.0)?) == change {
            db::record(
                p,
                &format!(
                    "{} · Session move notice deferred to next prompt",
                    field(t, "name")?
                ),
            )?;
        }
        Ok(())
    })
}

fn destination(data: &V, ProjectId(pid): ProjectId, TaskId(key): TaskId, change: &str) -> App<V> {
    let p = &data[pid];
    let t = db::task(p, key)?;
    if hooks::change(t) != change || hooks::notified(p, t)? {
        return Ok(V::Null);
    }
    let mut result = if change.starts_with("leave-") {
        if !yes(&t["detached"]) || yes(db::lookup(data, field(t, "detached")?)) {
            return Ok(V::Null);
        }
        json!({"sid":t["detached"],"window":t["detached_window"]})
    } else if yes(&t["window"]) && !yes(&t["finished"]) {
        json!({"sid":p["sid"],"window":t["window"]})
    } else {
        return Ok(V::Null);
    };
    if let Some(main) = t.get("main_agent") {
        result["main_agent"] = main.clone()
    }
    Ok(result)
}

fn save_result(
    ProjectId(pid): ProjectId,
    TaskId(key): TaskId,
    change: &str,
    state: &str,
    result: &str,
) -> App<()> {
    db::edit(|data| {
        let p = db::current(data, pid)?;
        let i = db::index(p, key)?;
        let t = &mut p["tasks"][i];
        if t["role_change"] == change && !yes(&t["finished"]) {
            t["role_notice"] = json!(state);
            let message = format!("{} · {result}", field(t, "name")?);
            db::record(p, &message)?;
        }
        Ok(())
    })
}

pub fn notify(args: &[String]) -> App<()> {
    rustix::process::setsid()?;
    let [pid, key, change, id, process, thread] = args else {
        return Err("Missing notification address".into());
    };
    let expected = Address {
        block: id.clone(),
        pid: process.parse()?,
        thread: thread.clone(),
    };
    let (pid, key) = (ProjectId(pid), TaskId(key));
    let fallback = |reason: &str| save_result(pid, key, change, "deferred", reason);
    let run = || -> App<()> {
        loop {
            let data = db::data()?;
            let dest = destination(&data, pid, key, change)?;
            if dest.is_null() {
                return Ok(());
            }
            let mut snapshot = panes(field(&dest, "sid")?, "")?;
            let panes = array_mut(&mut snapshot)?;
            let Some(i) = panes.iter().position(|p| {
                p["id"] == *id && p["window"] == dest["window"] && p["pid"] == expected.pid
            }) else {
                break;
            };
            if matches!(string(&panes[i]["state"]), "working" | "blocked") {
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
            routing::annotate(panes.iter_mut(), false)?;
            let pane = &panes[i];
            if !AgentStatus::from(string(&pane["state"])).available_for_notice()
                || target(panes, &dest).as_ref() != Some(&expected)
            {
                break;
            }
            let t = db::task(&data[pid.0], key.0)?;
            let message = if change.starts_with("join-") {
                "You joined a Rex project. Use the rex-project skill for coordination."
            } else if change.starts_with("leave-") {
                "You left the Rex project. Continue independently in this session."
            } else if yes(&t["lead"]) {
                "You're project lead. Keep your task. Follow the rex-project skill."
            } else {
                "You're no longer project lead. Continue your own task."
            };
            let mut attempt = delivery::Attempt::new(pane, message, None)?;
            let receipt = attempt.key.clone();
            let verify = |phase: &str| -> App<()> {
                if phase == "draft_possible"
                    && (change.starts_with("join-") || change.starts_with("leave-"))
                {
                    db::edit(|data| {
                        if destination(data, pid, key, change)? != dest {
                            return Err("Session changed".into());
                        }
                        db::record(
                            db::current(data, pid.0)?,
                            &format!(
                                "{} · Check move notice with rex-agent status {receipt}",
                                field(t, "name")?
                            ),
                        )
                    })?;
                } else if destination(&db::data()?, pid, key, change)? != dest {
                    return Err("Role or session changed".into());
                }
                Ok(())
            };
            let result = delivery::deliver(pane, delivery::Mode::Recorded(&mut attempt), verify);
            if let Err(e) = &result {
                if !attempt.started() {
                    return Err(e.to_string().into());
                }
                if !attempt.enter_possible {
                    return save_result(
                        pid,
                        key,
                        change,
                        "draft",
                        &format!(
                            "Role message not sent · Check draft · rex-agent status {receipt}"
                        ),
                    );
                }
            }
            if result.is_ok()
                && attempt
                    .outcome(76)
                    .is_ok_and(|v| v == delivery::DeliveryOutcome::Received)
            {
                return save_result(pid, key, change, "received", "Role notification received");
            }
            return save_result(
                pid,
                key,
                change,
                "unknown",
                &format!("Role message unconfirmed · rex-agent status {receipt}"),
            );
        }
        fallback("Role available on next prompt")
    };
    if let Err(error) = run() {
        fallback(&format!("Role available on next prompt · {error}"))?
    }
    Ok(())
}

pub fn banner(p: &V, selected: &V) -> String {
    let mut pending = vec![];
    for t in list(&p["tasks"]) {
        let state = string(&t["role_notice"]);
        let message = match state {
            "draft" => "Role message not sent · Check draft",
            "unknown" => "Role message unconfirmed · Check chat",
            "deferred" => "Role message not sent · Role applies on next prompt",
            "queued" => "Role message pending",
            _ => continue,
        };
        if yes(&t["window"]) && !yes(&t["finished"]) && !hooks::notified(p, t).unwrap_or(false) {
            pending.push((
                matches!(state, "deferred" | "queued"),
                t["id"] != selected["id"],
                message,
                t,
            ))
        }
    }
    let Some((_, _, msg, t)) = pending.iter().min_by_key(|v| (v.0, v.1)) else {
        return String::new();
    };
    let extra = if pending.len() > 1 {
        format!(" (+{})", pending.len() - 1)
    } else {
        String::new()
    };
    format!(
        "{msg}{extra} · {}",
        t["tab"].as_str().unwrap_or_else(|| string(&t["name"]))
    )
}

pub fn choose_lead(p: &V, row: &V, client: &str) -> App<String> {
    let (pid, sid) = (field(p, "id")?, field(p, "sid")?);
    let old = db::leader(p);
    let selected = &row["task"];
    let mut choices = vec![];
    if yes(selected)
        && old["id"] != selected["id"]
        && !yes(&selected["finished"])
        && yes(&row["panes"])
    {
        let mut label = format!("Make {} lead", field(selected, "name")?);
        if yes(old) {
            label.push_str(&format!(" (replace {})", field(old, "name")?))
        }
        choices.push(label);
    }
    choices.push(if yes(old) {
        format!("Remove {} as lead", field(old, "name")?)
    } else {
        "Start a new lead agent in a new worktree".into()
    });
    let Some(choice) = choose(
        usage::Action::PickLead,
        &choices,
        "Project leadership",
        None,
    )?
    else {
        return Ok(String::new());
    };
    if !choices.contains(&choice) {
        return Err("Invalid lead selection".into());
    }
    let new = if choices.last() == Some(&choice) {
        if !yes(old) {
            return tasks::ask_task(p, false, true, "", false, Some(client));
        }
        &V::Null
    } else {
        selected
    };
    let panes = match routing::snapshot(sid) {
        Ok(v) => v,
        Err(e) if yes(new) => return Err(e),
        Err(_) => json!([]),
    };
    if yes(new) {
        let expected = target(list(&row["panes"]), new);
        if expected.is_none() || expected != target(list(&panes), new) {
            return Err("Select a task with one verified Codex conversation and refresh".into());
        }
    }
    let jobs = db::edit(|data| {
        let current = db::current(data, pid)?;
        if current["sid"] != sid || db::leader(current) != old {
            return Err("Project leadership changed. Refresh Overview.".into());
        }
        let mut jobs = vec![];
        for t in [old, new].into_iter().filter(|v| yes(v)) {
            let key = TaskId::read(t)?;
            let i = db::index(current, key.0)?;
            let live = &mut current["tasks"][i];
            if yes(&live["finished"])
                || live["window"] != t["window"]
                || live.get("main_agent") != t.get("main_agent")
            {
                return Err("Task changed. Refresh Overview.".into());
            }
            let change = uid();
            live["lead"] = json!(t["id"] == new["id"]);
            live["role_change"] = json!(change);
            if let Some(address) = target(list(&panes), live) {
                live["role_notice"] = json!("queued");
                jobs.push((key, change, address));
            } else {
                live["role_notice"] = json!("deferred");
                db::record(
                    current,
                    &format!("{} · role available on next prompt", field(t, "name")?),
                )?;
            }
        }
        db::record(current, &choice)?;
        Ok(jobs)
    })?;
    pr_cache::badges(sid);
    for (key, change, address) in jobs {
        if address.spawn(ProjectId(pid), key, &change).is_err() {
            save_result(
                ProjectId(pid),
                key,
                &change,
                "deferred",
                "Notifier unavailable · role on next prompt",
            )?;
        }
    }
    Ok(choice)
}

pub fn choose_agent(p: &V, t: &V) -> App<String> {
    let (sid, wid, name) = (field(p, "sid")?, field(t, "window")?, field(t, "name")?);
    let old = &t["main_agent"];
    let saved = string(&old["thread"]);
    let mut options = Vec::new();
    let mut addresses = vec![];
    let data = routing::snapshot(sid)?;
    let absent = |p: &V| {
        !list(p).iter().any(|v| {
            v["thread"] == saved
                || v["id"] == old["block"] && yes(&v["codex"]) && !yes(&v["thread"])
        })
    };
    if agents::uuid(saved) && absent(&data) {
        options.push(format!("Resume saved conversation {saved} in a new pane"));
        addresses.push(None)
    }
    fn suffix(text: &str) -> String {
        text.chars()
            .skip(text.chars().count().saturating_sub(8))
            .collect()
    }
    for pane in list(&data)
        .iter()
        .filter(|v| v["window"] == wid && yes(&v["codex"]))
    {
        let Some(a) = Address::new(pane) else {
            continue;
        };
        let current = if old["block"] == a.block && saved == a.thread {
            "*"
        } else {
            "-"
        };
        options.push(format!(
            "{current} {}. {} · {} · {}",
            options.len() + 1,
            suffix(&a.block),
            suffix(&a.thread),
            field(pane, "title")?
        ));
        addresses.push(Some(a));
    }
    if options.is_empty() {
        return Err("Start or resume a named Codex in this tab, then press B again.".into());
    }
    let Some(choice) = choose(
        usage::Action::PickAgent,
        &options,
        &format!("Main agent for {name}"),
        None,
    )?
    else {
        return Ok(String::new());
    };
    let i = options
        .iter()
        .position(|s| *s == choice)
        .ok_or("Invalid selection")?;
    let pid = field(p, "id")?;
    let Some(a) = &addresses[i] else {
        if ask(&format!("Resume {saved} in {name}? [y/N] "))? != "y" {
            return Ok("Cancelled".into());
        }
        let data = db::data()?;
        let current = &data[pid];
        if current["sid"] != sid
            || db::by_window(current, wid) != t
            || !absent(&routing::snapshot(sid)?)
        {
            return Err("Task changed or conversation already open. Refresh Overview.".into());
        }
        rex(&[
            "split",
            "-s",
            sid,
            "-w",
            wid,
            "-c",
            field(t, "root")?,
            "--focus=false",
            "--shell=none",
            "--",
            "/bin/zsh",
            "-lic",
            r#"codex resume -c "shell_environment_policy.set.REX_BLOCK=\"$REX_BLOCK\"" "$1""#,
            "rex-project",
            saved,
        ])?;
        return Ok("Resuming main conversation · check the task tab".into());
    };
    if old["block"] == a.block && saved == a.thread {
        return Ok("Already the main agent".into());
    }
    if ask(&format!(
        "Set {choice} as main and invalidate pending reviews for this task? [y/N] "
    ))? != "y"
    {
        return Ok("Cancelled".into());
    }
    let main = json!({"block":a.block,"thread":a.thread,"revision":uid()});
    let mut proposed = t.clone();
    proposed["main_agent"] = main.clone();
    if target(list(&routing::snapshot(sid)?), &proposed).as_ref() != Some(a) {
        return Err("Selected agent changed. Press B and choose again.".into());
    }
    db::edit(|data| {
        let current = db::current(data, pid)?;
        let live = db::by_window(current, wid);
        if live["id"] != t["id"]
            || yes(&live["finished"])
            || current["sid"] != sid
            || live.get("main_agent") != t.get("main_agent")
        {
            return Err("Task or main agent changed. Refresh Overview.".into());
        }
        let i = db::index(current, field(t, "id")?)?;
        let live = &mut current["tasks"][i];
        live["main_agent"] = main;
        live["role_change"] = json!(uid());
        remove(live, "role_notice");
        db::record(current, &format!("{name} · Main agent set to {choice}"))
    })?;
    Ok("Main agent updated · role applies on next prompt".into())
}

pub fn address(p: &V, name: &str) -> App<V> {
    let mut p = p.clone();
    let sid = field(&p, "sid")?.to_owned();
    let panes = routing::snapshot(&sid)?;
    db::remember(&mut p, list(&panes))?;
    let t = db::task(&p, name)?;
    let data = db::data()?;
    let owner = db::by_window(db::lookup(&data, &sid), string(&t["window"]));
    let changed = "Cannot verify main agent. Select the task in Overview and press B.";
    if owner["id"] != t["id"]
        || yes(&owner["finished"])
        || owner.get("main_agent") != t.get("main_agent")
    {
        return Err(changed.into());
    }
    let a = target(list(&panes), t).ok_or(changed)?;
    Ok(json!({"block":a.block,"pid":a.pid,"thread":a.thread}))
}
