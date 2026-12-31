use super::*;
use std::collections::HashSet;

pub fn sections(a: &V) -> V {
    let mut output = vec![];
    let mut last = String::new();
    let prefs = &a["prefs"];
    for (i, id) in list(&a["ids"]).iter().enumerate() {
        let mut section = if yes(&a["sessions"]) {
            let row = &a["rows"][i];
            if yes(&row["task"]) && !yes(&a["search"]) && !yes(&a["picker"]) && !last.is_empty() {
                last.clone()
            } else if yes(&a["grouped"]) && yes(&row["group"]) {
                format!("Group · {}", string(&row["group"]))
            } else {
                match string(&row["state"]) {
                    "blocked" | "error" => "Needs attention",
                    _ if yes(&row["alert"]) => "Needs attention",
                    "done" => "New results",
                    "working" => "In progress",
                    _ => "Other sessions",
                }
                .to_owned()
            }
        } else if list(&prefs["hidden"]).contains(id) {
            "Hidden".into()
        } else if list(&prefs["pins"]).contains(id) {
            "Pinned".into()
        } else if list(&prefs["recent"]).contains(id) {
            "Recent".into()
        } else {
            "Discovered".into()
        };
        if section != last {
            output.push(json!([null, section]));
            std::mem::swap(&mut last, &mut section);
        }
        output.push(json!([i, id]));
    }
    V::Array(output)
}

pub fn repos(a: &V) -> V {
    let mut seen = HashSet::new();
    let mut paths = vec![];
    for path in list(&a["hidden"]) {
        if seen.insert(string(path)) && yes(&a["show"]) {
            paths.push(path)
        }
    }
    for path in list(&a["paths"]) {
        if seen.insert(string(path)) {
            paths.push(path)
        }
    }
    json!(paths)
}

pub fn run(a: &V) -> Result<V> {
    match string(&a["op"]) {
        "sections" => Ok(sections(a)),
        "repos" => Ok(repos(a)),
        _ => Err("Unknown Rex view operation".into()),
    }
}
