use super::*;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufReader, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub fn uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

// Every writer lock must pair with exactly one rollout. Only the CLI can receive input.
pub(super) fn writer(a: &V, reviewer_path: Option<&Path>) -> Option<V> {
    let root = Path::new(a["root"].as_str()?);
    let sessions = root.join("sessions");
    let dir = root.join("thread-writer-locks");
    let paths = list(&a["paths"])
        .iter()
        .map(|v| v.as_str().map(Path::new))
        .collect::<Option<Vec<_>>>()?;
    let mut locks: HashSet<_> = paths
        .iter()
        .copied()
        .filter(|p| p.parent() == Some(&dir))
        .collect();
    let mut primary = None;
    let mut side_chats = HashMap::new();
    let mut children = HashMap::new();
    let mut guardians = Vec::new();
    for path in paths {
        let name = path.file_name()?.to_str()?;
        if !path.starts_with(&sessions) || !name.starts_with("rollout-") {
            continue;
        }
        let stem = name.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
        let split = stem.len().checked_sub(36)?;
        let id = stem.get(split..)?;
        if !stem.get(..split)?.ends_with('-')
            || !uuid(id)
            || !locks.remove(dir.join(format!("{id}.lock")).as_path())
        {
            return None;
        }
        let line = BufReader::new(File::open(path).ok()?)
            .lines()
            .next()?
            .ok()?;
        let event: V = serde_json::from_str(&line).ok()?;
        let meta = &event["payload"];
        if meta["id"] != id {
            return None;
        }
        let source = &meta["source"];
        if meta["thread_source"] == "tui_side_chat" {
            if source != "cli" || meta["attached_thread"] != true || yes(&meta["parent_thread_id"])
            {
                return None;
            }
            side_chats.insert(id, meta["forked_from_id"].as_str()?.to_owned());
            continue;
        }
        if !meta["attached_thread"].is_null() && meta["attached_thread"] != false {
            return None;
        }
        // Resuming an independent review preserves its original exec source.
        // Only navigation supplies a previously verified fork path.
        if (source == "cli" || (source == "exec" && reviewer_path == Some(path)))
            && primary.is_none()
            && (meta["thread_source"].is_null() || meta["thread_source"] == "user")
        {
            primary = Some((id, path));
            continue;
        }
        let parent = meta["parent_thread_id"].as_str()?.to_owned();
        if source == &json!({"subagent":{"other":"guardian"}}) {
            guardians.push(parent);
        } else if source.as_object()?.len() == 1
            && source["subagent"].as_object()?.len() == 1
            && source["subagent"]["thread_spawn"]["parent_thread_id"] == parent
        {
            children.insert(id, parent);
        } else {
            return None;
        }
    }
    let (id, path) = primary?;
    if !locks.is_empty() {
        return None;
    }
    if side_chats.values().any(|origin| origin != id) {
        return None;
    }
    let mut verified = HashSet::from([id]);
    verified.extend(side_chats.keys().copied());
    while !children.is_empty() {
        let before = children.len();
        children.retain(|child, parent| {
            if verified.contains(parent.as_str()) {
                verified.insert(*child);
                false
            } else {
                true
            }
        });
        if before == children.len() {
            return None;
        }
    }
    guardians
        .iter()
        .all(|p| verified.contains(p.as_str()))
        .then(|| json!([id, path, !side_chats.is_empty()]))
}

fn part<'a>(item: &'a V, kind: &str) -> Option<&'a str> {
    let [one] = list(&item["content"]) else {
        return None;
    };
    if one["type"] != kind {
        return None;
    }
    one["text"].as_str()
}

pub(super) fn receipt(record: &V) -> Option<bool> {
    let mut file = File::open(record["path"].as_str()?).ok()?;
    let stat = file.metadata().ok()?;
    if record["file_id"] != json!([stat.dev(), stat.ino()]) {
        return None;
    }
    file.seek(SeekFrom::Start(record["offset"].as_u64()?))
        .ok()?;
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    loop {
        line.clear();
        reader.read_line(&mut line).ok()?;
        if !line.ends_with('\n') {
            return None;
        }
        let event: V = serde_json::from_str(&line).ok()?;
        let item = event.as_object()?.get("payload");
        if event["type"] == "response_item" && event["payload"]["role"] == "user" {
            let text = part(item?, "input_text")?;
            return Some(record["digest"] == format!("{:x}", Sha256::digest(text.as_bytes())));
        }
    }
}

pub(super) fn conversation(path: &str) -> Result<V> {
    let file = File::open(path).map_err(|_| "Cannot open conversation")?;
    let mut reader = BufReader::new(file);
    let mut messages = VecDeque::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        reader
            .read_until(b'\n', &mut line)
            .map_err(|_| "Cannot read conversation")?;
        if !line.ends_with(b"\n") {
            break;
        }
        if line.len() > 512000 {
            continue;
        }
        let event: V = serde_json::from_slice(&line).map_err(|_| "Invalid conversation event")?;
        let item = &event["payload"];
        if event["type"] != "response_item" || item["type"] != "message" {
            continue;
        }
        let role = string(&item["role"]);
        let kind = match role {
            "user" => "input_text",
            "assistant" if item["phase"] == "final_answer" => "output_text",
            _ => continue,
        };
        let Some(text) = part(item, kind).map(str::trim) else {
            continue;
        };
        if text.is_empty() || text.starts_with('<') || text.starts_with("# AGENTS.md") {
            continue;
        }
        if messages.len() == 12 {
            messages.pop_front();
        }
        messages.push_back(json!([role, text.chars().take(2000).collect::<String>()]));
    }
    Ok(json!(messages))
}

pub(super) fn foreground(a: &V) -> Result<V> {
    let pid = &a["pid"];
    let records = list(&a["records"]);
    if !yes(pid)
        || a["foreground"] != *pid
        || a["executable"] != "codex"
        || !records.iter().any(|r| r["owner"]["pid"] == *pid)
    {
        return Err("Codex target changed. Refresh Home and try again.".into());
    }
    let working = yes(&a["working"]);
    for r in records {
        match string(&r["state"]) {
            "done" | "idle" => {}
            "working" if working => {}
            _ if working => {
                return Err("Codex needs attention. Check the target pane before sending.".into())
            }
            _ => return Err("Agent is busy or needs input. Jump to the session first.".into()),
        }
    }
    Ok(V::Null)
}

// A task follows a verified conversation. Ambiguity is persisted as an empty
// object so closing one of two panes cannot silently transfer ownership.
pub fn route(task: &V, panes: &[V], reconcile: bool) -> V {
    let main = &task["main_agent"];
    let mut matches: Vec<_> = panes
        .iter()
        .enumerate()
        .filter(|(_, p)| yes(&p["codex"]) && p["window"] == task["window"])
        .collect();
    if !reconcile {
        if task.get("main_agent").is_some() {
            if !yes(&main["thread"]) {
                return V::Null;
            }
            matches.retain(|(_, p)| p["thread"] == main["thread"]);
            if matches.len() != 1 || matches[0].1["id"] != main["block"] {
                return V::Null;
            }
        }
        return match matches.as_slice() {
            [(index, _)] => json!(index),
            _ => V::Null,
        };
    }
    if !main.is_null() && !yes(&main["starting"]) {
        if yes(&main["thread"]) {
            matches.retain(|(_, p)| p["thread"] == main["thread"]);
            if let [(_, pane)] = matches.as_slice() {
                if yes(&pane["pid"]) && yes(&pane["id"]) && pane["id"] != main["block"] {
                    let mut moved = main.clone();
                    moved["block"] = pane["id"].clone();
                    moved["revision"] = json!(support::uid());
                    return moved;
                }
            }
        }
        return main.clone();
    }
    if yes(main) {
        matches.retain(|(_, p)| p["id"] == main["block"])
    }
    match matches.as_slice() {
        [] => main.clone(),
        [(_, p)] if yes(&p["id"]) && yes(&p["thread"]) && yes(&p["pid"]) => {
            json!({"block":p["id"],"thread":p["thread"],"revision":support::uid()})
        }
        [(_, p)] if yes(&p["id"]) && !yes(main) => {
            json!({"block":p["id"],"starting":true,"observed":true})
        }
        [(_, p)] if yes(&p["id"]) => main.clone(),
        [_] => V::Null,
        _ => json!({}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_unknown_or_unowned_status() {
        let mut evidence = json!({"pid":42,"foreground":42,"executable":"codex","working":true,
            "records":[{"owner":{"pid":42},"state":"working"},{"state":"blocked"}]});
        assert!(foreground(&evidence).is_err());
        evidence["records"][1]["state"] = json!("done");
        assert!(foreground(&evidence).is_ok());
        evidence["records"][0]["owner"]["pid"] = json!(43);
        assert!(foreground(&evidence).is_err());
    }

    #[test]
    fn require_one_text_part() {
        let input = json!({"type":"input_text","text":"ok"});
        assert_eq!(part(&json!({"content":[input]}), "input_text"), Some("ok"));
        assert_eq!(part(&json!({"content":[input,input]}), "input_text"), None);
        assert_eq!(part(&json!({"content":[input]}), "output_text"), None);
    }

    #[test]
    fn handoff_only_includes_completed_public_turns() {
        let mut log = tempfile::NamedTempFile::new().unwrap();
        for (role, phase, kind, text) in [
            ("user", "", "input_text", "# AGENTS.md instructions"),
            ("user", "", "input_text", "<environment_context>"),
            ("user", "", "input_text", "build the tool"),
            ("assistant", "commentary", "output_text", "progress"),
            ("assistant", "analysis", "output_text", "private"),
            ("assistant", "final_answer", "output_text", "built"),
            ("developer", "", "input_text", "developer"),
        ] {
            let event = json!({"type": "response_item", "payload": {
                "type": "message", "role": role, "phase": phase,
                "content": [{"type":kind, "text":text}]
            }});
            writeln!(log, "{event}").unwrap();
        }
        log.write_all(b"{").unwrap(); // A concurrent append is incomplete.
        assert_eq!(
            conversation(log.path().to_str().unwrap()).unwrap(),
            json!([["user", "build the tool"], ["assistant", "built"]])
        );
    }
}
