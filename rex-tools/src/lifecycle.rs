use super::*;
use std::path::Path;

pub fn identities(a: &V) -> Result<V> {
    let mut result = json!({});
    for pane in list(&a["panes"])
        .iter()
        .filter(|p| p["window"] == a["window"])
    {
        let id = pane["id"].as_str().ok_or("Missing pane ID")?;
        result[id] = if yes(&pane["codex"]) {
            if !yes(&pane["pid"]) {
                return Err("Cannot verify the Codex process. Review the tab again.".into());
            }
            let busy = !matches!(string(&pane["state"]), "idle" | "done" | "error");
            json!({"pid":pane["pid"],"busy":busy})
        } else {
            V::Null
        };
    }
    if !yes(&result) {
        return Err("No pane information for this tab".into());
    }
    Ok(result)
}

fn keep(a: &V) -> Result<V> {
    let root = Path::new(a["root"].as_str().ok_or("Missing checkout")?);
    let task = &a["task"];
    for other in a["others"].as_array().ok_or("Missing registry")? {
        if let Some(path) = other["root"].as_str() {
            if Path::new(path).starts_with(root) {
                return Ok(json!("another task uses it"));
            }
        }
        if !task.is_null()
            && other["repo"] == task["repo"]
            && other["base"] == task["branch"]
            && !yes(&other["root"])
        {
            return Ok(json!("a planned task needs this branch"));
        }
    }
    Ok(V::Null)
}

pub fn run(a: &V) -> Result<V> {
    match string(&a["op"]) {
        "identities" => identities(a),
        "keep" => keep(a),
        "review" => {
            let r = &a["request"];
            if r["lead"] != a["lead"]
                || r["head"] != a["head"]
                || r["base"] != a["base"]
                || !yes(&r["head"])
                || !yes(&r["base"])
            {
                return Err(
                    "Lead, base or head changed. Stop and request fresh confirmation.".into(),
                );
            }
            Ok(json!(r["merge"] == true))
        }
        _ => Err("Unknown lifecycle operation".into()),
    }
}
