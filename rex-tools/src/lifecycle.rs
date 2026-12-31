use super::*;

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
