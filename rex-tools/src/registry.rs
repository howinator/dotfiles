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

fn key(v: &V) -> Result<&str> {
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
