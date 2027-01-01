//! Local project commands. Share the same flock, directory and replace protocol
//! as older clients. Resolve prompts and external approvals before editing.
use super::*;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

fn io_error(err: io::Error) -> String {
    err.to_string()
}

fn read(root: &Path) -> Result<V> {
    let mut file = match fs::File::open(root.join("index.json")) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(json!({})),
        Err(e) => return Err(io_error(e)),
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(io_error)?;
    let mut data: V = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    // The registry is atomically replaced. Take the cutoff from the same
    // file we decoded, even if another writer has already replaced the path.
    if let Some(modified) = file
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
    {
        reviews::migrate_merge_cutoffs(&mut data, modified.as_secs_f64());
    }
    Ok(data)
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

pub fn decide(p: &mut V, text: &str, author: Option<usize>) -> support::App<()> {
    let revision = p["revision"]
        .as_u64()
        .and_then(|v| v.checked_add(1))
        .ok_or("Invalid revision")?;
    append(&dir(p)?.join("decisions.md"), &format!("- {text}"))?;
    if let Some(i) = author {
        if p["tasks"][i]["seen"] == p["revision"] {
            p["tasks"][i]["seen"] = json!(revision);
        }
    }
    p["revision"] = json!(revision);
    record(p, &format!("Decision · {text}"))
}

pub fn update(p: &mut V, i: usize, text: &str) -> support::App<()> {
    let folder = dir(p)?.join(key(&p["tasks"][i]["id"])?);
    support::private(&folder)?;
    support::atomic(&folder.join("status.md"), format!("{text}\n"))?;
    p["tasks"][i]["status"] = json!(text);
    task_event(
        p,
        i,
        &format!("{} · {text}", string(&p["tasks"][i]["name"])),
    )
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

fn active_reviews(data: &V) -> std::collections::BTreeSet<(String, String)> {
    data.as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .flat_map(|p| reviews::active_urls(p).map(move |url| (string(&p["sid"]).to_owned(), url)))
        .collect()
}

pub fn edit<T>(action: impl FnOnce(&mut V) -> support::App<T>) -> support::App<T> {
    edit_with(|| Ok(()), |data, ()| action(data))
}

// Registry first, then publication. Publishers never acquire the registry
// lock. Keep both locks through replacement, but neither during badge I/O.
pub fn edit_observed<T>(
    action: impl FnOnce(&mut V, &observations::Publication) -> support::App<T>,
) -> support::App<T> {
    edit_with(observations::publication, action)
}

fn edit_with<T, G>(
    acquire: impl FnOnce() -> support::App<G>,
    action: impl FnOnce(&mut V, &G) -> support::App<T>,
) -> support::App<T> {
    let dir = root();
    support::private(&dir)?;
    let _guard = support::lock(&dir.join("lock"), true)?;
    let mut data = data()?;
    let before = active_reviews(&data);
    let result = commit(&dir, &mut data, acquire()?, |data, guard| {
        let result = action(data, guard)?;
        for project in data.as_object_mut().ok_or("Invalid project registry")?.values_mut() {
            reviews::index_badges(project);
        }
        Ok(result)
    })?;
    // Includes worker exits, cancellation and recovery. Never call Rex under the registry lock.
    drop(_guard);
    let after = active_reviews(&data);
    for sid in before
        .symmetric_difference(&after)
        .map(|(sid, _)| sid)
        .collect::<std::collections::BTreeSet<_>>()
    {
        pr_cache::badges(sid);
    }
    Ok(result)
}

fn commit<T, G>(
    dir: &Path,
    data: &mut V,
    guard: G,
    action: impl FnOnce(&mut V, &G) -> support::App<T>,
) -> support::App<T> {
    let result = action(data, &guard)?;
    replace(dir, data, &support::uid())?;
    drop(guard);
    Ok(result)
}

#[test]
fn publication_waits_for_registry_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let path = dir.join("publish.lock");
    let mut data = json!({"phase":"waiting"});
    replace(dir, &data, "initial").unwrap();
    std::thread::scope(|scope| {
        commit(
            dir,
            &mut data,
            support::lock(&path, true).unwrap(),
            |data, _| {
                // Pause after validation. A competing publisher must see the
                // committed registry when its lock acquisition succeeds.
                let (tx, rx) = std::sync::mpsc::channel();
                let path = &path;
                scope.spawn(move || {
                    let blocked = support::lock(path, false).is_err();
                    tx.send(blocked).unwrap();
                    let _publisher = support::lock(path, true).unwrap();
                    assert_eq!(read(dir).unwrap()["phase"], "done");
                });
                assert!(rx.recv().unwrap());
                data["phase"] = json!("done");
                Ok(())
            },
        )
        .unwrap();
    });
    let rejected: support::App<()> = commit(
        dir,
        &mut data,
        support::lock(&path, true).unwrap(),
        |data, _| {
            data["phase"] = json!("invalid");
            Err("stale".into())
        },
    );
    assert!(rejected.is_err());
    let _publisher = support::lock(&path, false).unwrap();
    assert_eq!(read(dir).unwrap()["phase"], "done");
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

// Only user-visible task events advance recency. Pane discovery, polling,
// title sync and registry maintenance must leave this timestamp alone.
pub fn touch(task: &mut V) {
    task["activity_at"] = json!(support::now());
}

pub fn task_event(p: &mut V, i: usize, message: &str) -> support::App<()> {
    touch(&mut p["tasks"][i]);
    record(p, message)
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
    task_event(p, index, &format!("Planned {name}"))?;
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
    let change = project::claim(list(&p["tasks"]), &p["tasks"][target], actor, action)?;
    if let Some(change) = change {
        let msg = &change.message;
        let plan = &mut p["tasks"][target];
        touch(plan);
        match change.action {
            project::Claim::Assign => plan["claimed_by"] = json!(change.owner),
            project::Claim::Release => support::remove(plan, "claimed_by"),
            project::Claim::Complete => plan["finished"] = json!("finished"),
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
    task_event(p, index, &event)
}

// Commit only if each reservation still matches the snapshot. Never resolve
// two competing assignments by overwriting the one that arrived first.
pub fn remember(p: &mut V, panes: &[V]) -> support::App<()> {
    let mut changes = vec![];
    for (index, t) in list(&p["tasks"]).iter().enumerate() {
        if !yes(&t["window"]) || yes(&t["finished"]) {
            continue;
        }
        let main = agents::reconcile_assignment(t, panes).persist();
        if main != t["main_agent"] {
            changes.push((index, main))
        }
    }
    if changes.is_empty() {
        return Ok(());
    }
    edit(|data| {
        let current = current(data, ProjectId::read(p)?.0)?;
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

#[test]
fn legacy_merge_cutoff_survives_registry_replacement_without_redating_work() {
    use std::time::{Duration, UNIX_EPOCH};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let original = json!({"p":{"reviews":{
        "legacy":{"state":"Verify merge","url":"pr","head":"a"},
        "modern":{"state":"Verify merge","url":"other","head":"b","activity_at":50},
        "cancelled":{"state":"Cancelled"}
    }}});
    let save = |data: &V, seconds| {
        replace(root, data, "test").unwrap();
        fs::File::open(root.join("index.json"))
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    };
    save(&original, 100);
    let migrated = read(root).unwrap();
    let mut expected = original;
    expected["p"]["reviews"]["legacy"]["verify_after"] = json!(100.);
    assert_eq!(migrated, expected);
    save(&migrated, 200);
    let saved = read(root).unwrap();
    assert_eq!(saved, expected);
    let mut pr = json!({"state":"OPEN","url":"pr","headRefOid":"a","githubObservedAt":100});
    assert!(reviews::unresolved_merge(&saved["p"], &pr, false).is_some());
    pr["githubObservedAt"] = json!(101);
    assert!(reviews::unresolved_merge(&saved["p"], &pr, false).is_none());
}
