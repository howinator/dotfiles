//! Local project commands. Share the same flock, directory and replace protocol
//! as older clients. No lock is held across an interactive Rex or Git request.
use super::*;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

fn io_error(err: io::Error) -> String {
    err.to_string()
}

fn read(root: &Path) -> Result<V> {
    match fs::read(root.join("index.json")) {
        Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(e.to_string()),
    }
}

pub fn key(v: &V) -> Result<&str> {
    v.as_str()
        .filter(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
        .ok_or_else(|| "Invalid registry key".into())
}

fn replace(root: &Path, data: &V, id: &str) -> Result<()> {
    let pending = root.join(format!("index-{id}.tmp"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&pending)
        .map_err(io_error)?;
    let mut write = || -> io::Result<()> {
        serde_json::to_writer_pretty(&mut file, data)?;
        file.sync_all()?;
        fs::rename(&pending, root.join("index.json"))
    };
    if let Err(e) = write() {
        let _ = fs::remove_file(&pending);
        return Err(e.to_string());
    }
    Ok(())
}

fn append(path: &Path, text: &str) -> Result<()> {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .map_err(io_error)?;
    writeln!(file, "{text}").map_err(io_error)
}

fn find(tasks: &[V], name: &V) -> Result<usize> {
    tasks
        .iter()
        .position(|t| t["name"] == *name || t["id"] == *name)
        .ok_or_else(|| format!("Unknown task {}", string(name)))
}

fn apply(a: &V, p: &mut V, dir: &Path) -> Result<V> {
    let cmd = string(&a["cmd"]);
    let tasks = p["tasks"].as_array().ok_or("Missing tasks")?;
    let actor = tasks
        .iter()
        .position(|t| yes(&a["window"]) && t["window"] == a["window"]);
    if cmd == "show" {
        let mut task = tasks[find(tasks, &a["task"])?].clone();
        if yes(&task["claimed_by"]) {
            task["claimant"] = tasks[find(tasks, &task["claimed_by"])?]["name"].clone()
        }
        return Ok(task);
    }
    if cmd == "brief" {
        let brief = fs::read_to_string(dir.join("brief.md")).map_err(io_error)?;
        let decisions = fs::read_to_string(dir.join("decisions.md")).map_err(io_error)?;
        let text = project::context(
            &json!({"project":p,"brief":brief,"decisions":decisions}),
            tasks,
        )?;
        if let Some(i) = actor {
            p["tasks"][i]["seen"] = p["revision"].clone()
        }
        return Ok(text);
    }
    let mut output = V::Null;
    let message = if cmd == "decide" {
        let revision = p["revision"]
            .as_u64()
            .and_then(|v| v.checked_add(1))
            .ok_or("Invalid revision")?;
        let text = a["message"].as_str().ok_or("Missing decision")?;
        append(&dir.join("decisions.md"), &format!("- {text}"))?;
        if let Some(i) = actor {
            if p["tasks"][i]["seen"] == p["revision"] {
                p["tasks"][i]["seen"] = json!(revision)
            }
        }
        p["revision"] = json!(revision);
        format!("Decision · {text}")
    } else {
        let i = actor.ok_or("Run inside a project task")?;
        let t = &tasks[i];
        let name = string(&t["name"]).to_owned();
        match cmd {
            "ready" => {
                if !yes(&t["root"]) || yes(&t["finished"]) {
                    return Err("Choose a started task".into());
                }
                p["tasks"][i]["ready"] = json!(true);
                format!("{name} ready")
            }
            "update" => {
                let text = a["message"].as_str().ok_or("Missing update")?;
                let folder = dir.join(key(&t["id"])?);
                fs::create_dir_all(&folder).map_err(io_error)?;
                fs::write(folder.join("status.md"), format!("{text}\n")).map_err(io_error)?;
                p["tasks"][i]["status"] = json!(text);
                format!("{name} · {text}")
            }
            "claim" | "release" | "complete" => {
                let j = find(tasks, &a["task"])?;
                let plan = &tasks[j];
                let event = project::claim(tasks, plan, t, cmd)?;
                let verb = match cmd {
                    "claim" => format!("Claimed by {name}"),
                    "complete" => format!("Completed by {name}"),
                    _ => "Released".into(),
                };
                output = json!(format!("{} · {verb}", string(&plan["name"])));
                if event.is_null() {
                    return Ok(output);
                }
                let owner = t["id"].clone();
                let target = &mut p["tasks"][j];
                match cmd {
                    "claim" => target["claimed_by"] = owner,
                    "complete" => target["finished"] = json!("finished"),
                    _ => {
                        target
                            .as_object_mut()
                            .ok_or("Invalid plan")?
                            .shift_remove("claimed_by");
                    }
                }
                p["claim_change"] = json!({"id":a["id"],"message":event});
                string(&event).to_owned()
            }
            _ => return Err("Unknown registry command".into()),
        }
    };
    let event = json!({"at":a["at"],"message":message});
    let mut history = list(&p["events"]).to_vec();
    history.push(event.clone());
    history.drain(..history.len().saturating_sub(100));
    p["events"] = V::Array(history);
    append(&dir.join("events.jsonl"), &event.to_string())?;
    Ok(output)
}

pub fn run(a: &V) -> Result<V> {
    let root = Path::new(a["root"].as_str().ok_or("Missing registry")?);
    if a["cmd"] == "projects" {
        let data = read(root)?;
        return Ok(json!(data
            .as_object()
            .ok_or("Invalid registry")?
            .values()
            .map(|p| format!(
                "{} {} {}",
                string(&p["id"]),
                string(&p["name"]),
                string(&p["sid"])
            ))
            .collect::<Vec<_>>()));
    }
    if !root.is_dir() {
        return Err("Use rex-project init NAME from a task first".into());
    }
    let lock = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(root.join("lock"))
        .map_err(io_error)?;
    lock.lock().map_err(io_error)?;
    let mut data = read(root)?;
    let p = data
        .as_object_mut()
        .ok_or("Invalid registry")?
        .values_mut()
        .find(|p| p["sid"] == a["sid"])
        .ok_or("Use rex-project init NAME from a task first")?;
    let dir = root.join(key(&p["id"])?);
    let result = apply(a, p, &dir)?;
    if a["cmd"] != "show" {
        replace(root, &data, key(&a["id"])?)?
    }
    Ok(result)
}

pub fn root() -> std::path::PathBuf {
    support::state("rex-projects")
}

pub fn data() -> support::App<V> {
    let data = read(&root())?;
    if !data.is_object() {
        return Err("Invalid project registry".into());
    }
    Ok(data)
}

pub fn lookup<'a>(data: &'a V, sid: &str) -> &'a V {
    data.as_object()
        .and_then(|o| o.values().find(|p| p["sid"] == sid))
        .unwrap_or(&V::Null)
}
pub fn by_window<'a>(p: &'a V, window: &str) -> &'a V {
    list(&p["tasks"])
        .iter()
        .find(|t| !window.is_empty() && t["window"] == window)
        .unwrap_or(&V::Null)
}

pub fn cache_id(t: &V) -> support::App<String> {
    Ok(format!("task:{}", key(&t["id"])?))
}

pub fn edit<T>(action: impl FnOnce(&mut V) -> support::App<T>) -> support::App<T> {
    let dir = root();
    support::private(&dir)?;
    let _guard = support::lock(&dir.join("lock"), true)?;
    let mut data = data()?;
    let result = action(&mut data)?;
    replace(&dir, &data, &support::uid())?;
    Ok(result)
}

pub fn dir(p: &V) -> support::App<std::path::PathBuf> {
    Ok(root().join(key(&p["id"])?))
}

pub fn current<'a>(data: &'a mut V, id: &str) -> support::App<&'a mut V> {
    data.get_mut(id)
        .filter(|p| p["id"] == id && p["tasks"].is_array())
        .ok_or_else(|| "Project changed".into())
}

pub fn index(p: &V, name: &str) -> support::App<usize> {
    Ok(find(list(&p["tasks"]), &json!(name))?)
}

pub fn task<'a>(p: &'a V, name: &str) -> support::App<&'a V> {
    Ok(&p["tasks"][index(p, name)?])
}

pub fn leader(p: &V) -> &V {
    list(&p["tasks"])
        .iter()
        .find(|t| yes(&t["lead"]) && !yes(&t["finished"]))
        .unwrap_or(&V::Null)
}

pub fn owner(p: &V) -> &V {
    let lead = leader(p);
    if yes(&lead["window"]) {
        return lead;
    }
    list(&p["tasks"])
        .first()
        .filter(|t| !yes(&t["finished"]))
        .unwrap_or(&V::Null)
}

pub fn is_owner(p: &V, wid: &str, block: &str, thread: &str) -> bool {
    let owner = owner(p);
    if wid.is_empty() || owner["window"] != wid {
        return false;
    }
    let Some(main) = owner.get("main_agent") else {
        return true;
    };
    !thread.is_empty() && !block.is_empty() && main["thread"] == thread && main["block"] == block
}

pub fn context(p: &V) -> support::App<String> {
    let path = dir(p)?;
    let notes = json!({"project":p,"brief":fs::read_to_string(path.join("brief.md"))?,
        "decisions":fs::read_to_string(path.join("decisions.md"))?});
    Ok(string(&project::context(&notes, list(&p["tasks"]))?).to_owned())
}

pub fn record(p: &mut V, message: &str) -> support::App<()> {
    let event = json!({"at":support::now() as u64,"message":message});
    let mut events = list(&p["events"]).to_vec();
    events.push(event.clone());
    events.drain(..events.len().saturating_sub(100));
    p["events"] = V::Array(events);
    append(&dir(p)?.join("events.jsonl"), &event.to_string())?;
    Ok(())
}

pub fn valid_name(name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    name.starts_with(word)
        && name.chars().count() <= 80
        && name.chars().all(|c| word(c) || "./ -".contains(c))
}

pub fn create(data: &mut V, sid: &str, name: &str, repo: &str) -> support::App<String> {
    if !valid_name(name) || yes(lookup(data, sid)) {
        return Err("Choose a project name in an unassigned session".into());
    }
    let id = support::uid();
    let path = root().join(&id);
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(&path)?;
    for note in ["brief.md", "decisions.md"] {
        support::atomic(&path.join(note), "")?
    }
    data[&id] = json!({"id":id,"sid":sid,"name":name,"repo":repo,"tasks":[],"revision":0});
    record(&mut data[&id], &format!("Created {name}"))?;
    Ok(id)
}

pub fn propose(
    p: &mut V,
    name: &str,
    prompt: &str,
    repo: &str,
    base: &str,
    after: &[&str],
    lead: bool,
) -> support::App<usize> {
    let t = project::propose(
        list(&p["tasks"]),
        &json!({"name":name,"prompt":prompt,"repo":repo,"base":base,"after":after,
        "id":support::uid(),"lead":lead}),
    )?;
    let tasks = support::array_mut(&mut p["tasks"])?;
    let index = tasks.len();
    tasks.push(t);
    record(p, &format!("Planned {name}"))?;
    Ok(index)
}

pub fn unclaimed(p: &V, t: &V) -> support::App<()> {
    if yes(&t["claimed_by"]) {
        return Err(format!(
            "{} · {}",
            string(&t["name"]),
            project::label(list(&p["tasks"]), t)?
        )
        .into());
    }
    Ok(())
}

pub fn outstanding(p: &V, t: &V) -> V {
    if !yes(&t["id"]) {
        return json!({});
    }
    V::Object(
        list(&p["tasks"])
            .iter()
            .filter(|x| x["claimed_by"] == t["id"] && !yes(&x["finished"]))
            .map(|x| (string(&x["id"]).into(), x["name"].clone()))
            .collect(),
    )
}

pub fn change_claim(p: &mut V, target: usize, actor: &V, action: &str) -> support::App<()> {
    let message = project::claim(list(&p["tasks"]), &p["tasks"][target], actor, action)?;
    if let Some(msg) = message.as_str() {
        let plan = &mut p["tasks"][target];
        match action {
            "claim" => plan["claimed_by"] = actor["id"].clone(),
            "release" => support::remove(plan, "claimed_by"),
            "complete" => plan["finished"] = json!("finished"),
            _ => return Err("Invalid claim change".into()),
        }
        record(p, msg)?;
        p["claim_change"] = json!({"id":support::uid(),"message":msg});
    }
    Ok(())
}

pub fn ready(p: &mut V, index: usize) -> support::App<()> {
    let t = &mut p["tasks"][index];
    if !yes(&t["root"]) || yes(&t["finished"]) {
        return Err("Choose a started task".into());
    }
    t["ready"] = json!(true);
    let event = format!("{} ready", string(&t["name"]));
    record(p, &event)
}

// Commit only if each reservation still matches the snapshot. Never resolve
// two competing assignments by overwriting the one that arrived first.
pub fn remember(p: &mut V, panes: &[V]) -> support::App<()> {
    let mut changes = vec![];
    for (index, t) in list(&p["tasks"]).iter().enumerate() {
        if !yes(&t["window"]) || yes(&t["finished"]) {
            continue;
        }
        let main = agents::route(t, panes, true);
        if main != t["main_agent"] {
            changes.push((index, main))
        }
    }
    if changes.is_empty() {
        return Ok(());
    }
    edit(|data| {
        let current = current(data, support::field(p, "id")?)?;
        for (i, main) in &changes {
            let t = &p["tasks"][*i];
            let live = by_window(current, support::field(t, "window")?);
            if p["sid"] != current["sid"]
                || live["id"] != t["id"]
                || yes(&live["finished"])
                || live.get("main_agent") != t.get("main_agent")
            {
                return Err("Task or main agent changed. Refresh Overview.".into());
            }
            let pos = index(current, support::field(t, "id")?)?;
            if yes(&t["main_agent"]["thread"]) {
                record(
                    current,
                    &format!("{} · Reconnected main conversation", string(&t["name"])),
                )?
            }
            current["tasks"][pos]["main_agent"] = main.clone();
        }
        Ok(())
    })?;
    for (i, main) in changes {
        p["tasks"][i]["main_agent"] = main
    }
    Ok(())
}
