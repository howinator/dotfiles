//! Discover live local writers on every check. Never infer identity from preview text.
use super::*;
use agents::Writer;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::Command;
use support::*;

pub fn codex() -> App<PathBuf> {
    let root = std::env::var_os("CODEX_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".codex"));
    Ok(root.canonicalize()?)
}

fn titles(root: &Path) -> App<HashMap<String, String>> {
    let mut names = HashMap::new();
    for row in BufReader::new(File::open(root.join("session_index.jsonl"))?).lines() {
        let Ok(entry) = serde_json::from_str::<V>(&row?) else {
            continue;
        };
        if let (Some(id), Some(name)) = (entry["id"].as_str(), entry.get("thread_name")) {
            names.insert(id.to_owned(), string(name).to_owned());
        }
    }
    Ok(names)
}

fn processes(pids: &HashSet<u64>, ps: &str) -> HashMap<u64, u64> {
    // Rex may report the npm wrapper. A second native child is ambiguous.
    let mut owners: HashMap<u64, HashSet<u64>> = HashMap::new();
    for line in ps.lines() {
        let mut fields = line.split_whitespace();
        let Some(pid) = fields.next().and_then(|s| s.parse().ok()) else {
            continue;
        };
        let Some(ppid) = fields.next().and_then(|s| s.parse().ok()) else {
            continue;
        };
        let name = fields.collect::<Vec<_>>().join(" ");
        if Path::new(&name).file_name() != Some("codex".as_ref()) {
            continue;
        }
        let owner = if pids.contains(&pid) { pid } else { ppid };
        if pids.contains(&owner) {
            owners.entry(owner).or_default().insert(pid);
        }
    }
    owners
        .into_iter()
        .filter_map(|(owner, children)| {
            (children.len() == 1).then(|| (*children.iter().next().unwrap(), owner))
        })
        .collect()
}

fn writers(
    root: &Path,
    pids: &HashSet<u64>,
    reviewer_path: Option<&Path>,
) -> App<HashMap<u64, Writer>> {
    let mut pending = processes(pids, &support::run("ps", &["-axo", "pid=,ppid=,comm="])?);
    let mut live = HashMap::new();
    // lsof can exit 1 with valid partial results on macOS. Only repeat the read.
    for _ in 0..2 {
        if pending.is_empty() {
            break;
        }
        let ids = pending
            .keys()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let output = capture(
            Command::new("lsof").args(["-nP", "-Fpn", "-p", &ids]),
            None,
            6,
        )?;
        if !matches!(output.status.code(), Some(0 | 1)) {
            return Err("Cannot verify writer files".into());
        }
        let mut files: HashMap<u64, BTreeSet<&str>> = HashMap::new();
        let mut pid = None;
        for line in output.out.lines() {
            if let Some(raw) = line.strip_prefix('p') {
                pid = raw.parse().ok()
            }
            if let (Some(id), Some(path)) = (pid, line.strip_prefix('n')) {
                if pending.contains_key(&id) && Path::new(path).starts_with(root) {
                    files.entry(id).or_default().insert(path);
                }
            }
        }
        for (id, paths) in files {
            if let Some(writer) = agents::writer(root, &paths, reviewer_path) {
                live.insert(pending.remove(&id).unwrap(), writer);
            }
        }
    }
    Ok(live)
}

/// A completed review fork can be focused, never addressed for delivery.
pub fn reviewer_block(sid: &str, window: &str, path: &Path) -> App<String> {
    let rows = panes(sid, "")?;
    let candidates: Vec<_> = list(&rows)
        .iter()
        .filter(|p| p["window"] == window && yes(&p["codex"]))
        .filter_map(|p| Some((p["pid"].as_u64()?, p["id"].as_str()?)))
        .collect();
    let ids = candidates.iter().map(|(pid, _)| *pid).collect();
    let live = writers(&codex()?, &ids, Some(path))?;
    let mut matching = candidates.into_iter().filter_map(|(pid, id)| {
        let w = live.get(&pid)?;
        (Path::new(&w.path) == path && !w.side_chat).then_some(id)
    });
    match (matching.next(), matching.next()) {
        (Some(id), None) => Ok(id.into()),
        _ => Err(
            "Reviewer pane unavailable or switching threads. Check the saved tab and retry.".into(),
        ),
    }
}

// The indexed writer identifies the main conversation even while /btw owns the title.
fn identity(writer: &Writer, names: &HashMap<String, String>) -> Option<V> {
    let name = names.get(&writer.thread)?;
    if name.is_empty() || !printable(name) {
        return None;
    }
    Some(
        json!({"title":name,"thread":writer.thread,"path":writer.path,"side_chat":writer.side_chat}),
    )
}

// Input also needs evidence that the terminal is showing the named thread.
fn binding(writer: &Writer, terminal: &str, names: &HashMap<String, String>) -> Option<V> {
    let info = identity(writer, names)?;
    let name = info["title"].as_str()?;
    let (title, dir) = terminal.split_once(" | ")?;
    if dir.is_empty() || dir.contains(" | ") {
        return None;
    }
    // A verified writer identifies the conversation, even when two titles
    // share the first 45 characters. Never discover a thread by its prefix.
    let matches = |s: &str| {
        s == name
            || s.strip_suffix("...").is_some_and(|start| {
                start.chars().count() == 45 && name.starts_with(start) && name.chars().count() > 48
            })
    };
    if !matches(title) {
        let mut chars = title.chars();
        if !matches!(chars.next(), Some('⠁'..='⣿' | '✓' | '✔' | '✅'))
            || !matches(chars.as_str().strip_prefix(' ')?)
        {
            return None;
        }
    }
    Some(info)
}

pub fn pane_lock(id: &str) -> App<File> {
    if !valid_key(id) {
        return Err("Invalid block".into());
    }
    let dir = state("rex-attention/agents");
    private(&dir)?;
    lock(&dir.join(format!("{id}.lock")), false)
        .map_err(|_| "Another sender is using this pane".into())
}

fn sync_label(p: &V) -> App<()> {
    let (id, sid, name) = (field(p, "id")?, field(p, "session_id")?, field(p, "title")?);
    let _lock = pane_lock(id)?;
    let dir = state("rex-attention/agents");
    let path = dir.join(format!("{id}.label.json"));
    let saved = if path.try_exists()? {
        read_json(&path)?
    } else {
        let old = dir.join(id);
        let last = if old.try_exists()? {
            fs::read_to_string(old)?
        } else {
            "shell".into()
        };
        json!({"current":last})
    };
    let label = &p["label"];
    if !yes(label) || (*label != saved["current"] && *label != saved["pending"]) {
        return Ok(());
    }
    if label != name {
        let current = rex_json(&["block", "inspect", "-s", sid, id, "--json"])?;
        if current["block"]["label"] != *label {
            return Ok(());
        }
        let proc = rex_json(&["block", "call", "-s", sid, "-b", id, "process", "{}"])?;
        if proc["foreground"]["pid"] != p["pid"] {
            return Ok(());
        }
        atomic(&path, json!({"current":label,"pending":name}).to_string())?;
        rex(&["block", "rename", "-s", sid, "--", id, name])?;
    } else if saved.get("pending").is_none() {
        return Ok(());
    }
    atomic(&path, json!({"current":name}).to_string())
}

pub fn annotate<'a>(panes: impl Iterator<Item = &'a mut V>, sync: bool) -> App<()> {
    discover(panes, sync, |writer, _, names| identity(writer, names))
}

pub fn input_candidates<'a>(panes: impl Iterator<Item = &'a mut V>) -> App<()> {
    discover(panes, false, |writer, terminal, names| {
        // Retain attachment evidence for diagnostics even when /btw took
        // the terminal title. Never supply a thread without title binding.
        binding(writer, terminal, names)
            .or_else(|| writer.side_chat.then(|| json!({"side_chat":true})))
    })
}

fn discover<'a>(
    panes: impl Iterator<Item = &'a mut V>,
    sync: bool,
    resolve: impl Fn(&Writer, &str, &HashMap<String, String>) -> Option<V>,
) -> App<()> {
    let mut codex_panes: Vec<_> = panes.filter(|p| yes(&p["codex"])).collect();
    if codex_panes.is_empty() {
        return Ok(());
    }
    for pane in &mut codex_panes {
        for key in ["thread", "path", "side_chat"] {
            remove(pane, key)
        }
    }
    let root = codex()?;
    let ids = codex_panes
        .iter()
        .filter_map(|p| p["pid"].as_u64())
        .collect();
    let live = writers(&root, &ids, None)?;
    let names = titles(&root)?;
    for pane in codex_panes {
        let Some(writer) = pane["pid"].as_u64().and_then(|id| live.get(&id)) else {
            continue;
        };
        if let Some(info) = resolve(writer, string(&pane["terminal"]), &names) {
            extend(pane, info);
            if sync {
                let _ = sync_label(pane);
            }
        }
    }
    Ok(())
}

pub fn all(sessions: &mut V, sync: bool) -> App<()> {
    annotate(
        array_mut(sessions)?.iter_mut().flat_map(|s| {
            s.get_mut("panes")
                .and_then(V::as_array_mut)
                .into_iter()
                .flatten()
        }),
        sync,
    )
}

pub fn snapshot(sid: &str) -> App<V> {
    let mut data = panes(sid, "")?;
    annotate(array_mut(&mut data)?.iter_mut(), false)?;
    Ok(data)
}

pub fn main_pane<'a>(task: &V, panes: &'a [V]) -> Option<&'a V> {
    agents::resolve_main_agent(task, panes)
}

// A relay route identifies a process only. Pin the writer before inspecting
// the foreground and require the same rollout again inside inspect.
pub fn inspect_drop(sid: &str, id: &str, pid: u64) -> App<String> {
    let live = writers(&codex()?, &HashSet::from([pid]), None)?;
    let writer = live.get(&pid).ok_or("Missing Codex writer")?;
    if writer.side_chat {
        return Err("Close /btw before delivery".into());
    }
    inspect(
        &json!({"session_id":sid,"id":id,"pid":pid,"thread":writer.thread,"path":writer.path}),
        false,
    )
}

pub fn inspect(pane: &V, working: bool) -> App<String> {
    let (sid, id, thread) = (
        field(pane, "session_id")?,
        field(pane, "id")?,
        field(pane, "thread")?,
    );
    let pid = pane["pid"]
        .as_u64()
        .ok_or("Cannot verify the Codex process")?;
    let call =
        |method: &str, args: &str| rex_json(&["block", "call", "-s", sid, "-b", id, method, args]);
    let status = call("program_status", "{}")?;
    let records: Vec<_> = list(&status["records"])
        .iter()
        .filter(|r| {
            r.get("effective_app")
                .filter(|v| yes(v))
                .unwrap_or(&r["app"])
                == "codex"
        })
        .collect();
    let process = call("process", "{}")?;
    let fg = &process["foreground"];
    let exe = fg["script"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(string(&fg["path"]));
    agents::foreground(&json!({"records":records,"pid":pid,"foreground":fg["pid"],
        "executable":Path::new(exe).file_name().and_then(|s|s.to_str()),"working":working}))?;
    let root = codex()?;
    let live = writers(&root, &HashSet::from([pid]), None)?;
    let writer = live.get(&pid).ok_or("Codex thread changed or ambiguous")?;
    const SIDE: &str =
        "side_chat: Return to the main prompt with Ctrl+/ and check the title before retrying.";
    // Direct CLI sends pin a writer and repeat this check before both writes.
    // Keep relay drops and unrecorded follow-ups on the stricter policy.
    if writer.side_chat != (pane["side_chat"] == true) || (working && writer.side_chat) {
        return Err(SIDE.into());
    }
    let title = call("title", "{}")?;
    let name = string(&title["title"]);
    if name.contains("Action Required") {
        return Err("Answer the pending question in the session first.".into());
    }
    if title["owner"]["pid"] != pid {
        return Err("Cannot verify the current Codex thread".into());
    }
    let bound = binding(writer, name, &titles(&root)?).is_some();
    if writer.side_chat && !bound {
        return Err(SIDE.into());
    }
    if writer.thread != thread || !bound || (yes(&pane["path"]) && pane["path"] != writer.path) {
        return Err("Codex thread changed or ambiguous".into());
    }
    let screen = call(
        "format",
        r#"{"format":"vt","trim":true,"extra_cursor":true}"#,
    )?;
    if yes(&screen["id"]) {
        return Err("Incomplete terminal capture.".into());
    }
    let content = field(&screen, "content")?;
    match composer::side_hint(content) {
        composer::SideHint::Side => return Err(SIDE.into()),
        composer::SideHint::Absent if writer.side_chat => return Err(SIDE.into()),
        _ => (),
    }
    Ok(content.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wrappers_and_exact_titles() {
        let ps = "5 2 /bin/codex\n6 2 /bin/codex\n7 4 /bin/codex\n8 1 /bin/codex";
        assert_eq!(
            processes(&HashSet::from([2, 4, 8]), ps),
            HashMap::from([(7, 4), (8, 8)])
        );
        let names = HashMap::from([("a".into(), "Task".into())]);
        let info = Writer {
            thread: "a".into(),
            path: "/log".into(),
            side_chat: false,
        };
        assert!(binding(&info, "⠏ Task | dir", &names).is_some());
        for s in [
            "Other | dir",
            "Task | ",
            "Task | x | dir",
            " Task | x",
            "Task\n | dir",
        ] {
            assert!(binding(&info, s, &names).is_none());
        }
    }

    #[test]
    fn shortened_title_still_requires_the_verified_writer() {
        let start = "猫".repeat(45);
        let full = format!("{start} longer task");
        let names = HashMap::from([
            ("a".into(), full.clone()),
            ("b".into(), format!("{start} another task")),
            ("c".into(), format!("{start}abc")),
        ]);
        let info = Writer {
            thread: "a".into(),
            path: "/log".into(),
            side_chat: false,
        };
        let short = format!("{start}... | dir");
        for title in [&short, &format!("⠴ {short}"), &format!("{full} | dir")] {
            let found = binding(&info, title, &names).unwrap();
            assert_eq!(found["thread"], "a");
            assert_eq!(found["title"], full);
        }
        for title in [
            short.replacen('猫', "", 1),
            short.replacen('猫', "y", 1),
            format!("{start}… | dir"),
            format!("{short} | other"),
        ] {
            assert!(binding(&info, &title, &names).is_none());
        }
        for id in ["c", "missing"] {
            assert!(binding(
                &Writer {
                    thread: id.into(),
                    path: "/log".into(),
                    side_chat: false
                },
                &short,
                &names
            )
            .is_none());
        }
    }
}
