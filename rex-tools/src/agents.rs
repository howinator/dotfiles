use super::*;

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
