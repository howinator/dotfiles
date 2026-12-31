//! Navigation shared by the CLI, Overview, Home and reviewer chat.
use super::*;
use registry as db;
use support::*;

pub fn overview(p: &mut V) -> App<()> {
    let sid = field(p, "sid")?.to_owned();
    if windows(&sid)?.get(string(&p["overview"])).is_none() {
        let result = rex_json(&[
            "window",
            "new",
            "-s",
            &sid,
            "Overview",
            "--focus=false",
            "--json",
            "-c",
            field(p, "repo")?,
            "--shell=none",
            "--",
            &executable()?.to_string_lossy(),
            "project",
            "board",
        ])?;
        p["overview"] = json!(field(&result, "window_id")?);
        rex(&[
            "window",
            "move",
            "-s",
            &sid,
            field(p, "overview")?,
            "--index",
            "1",
        ])?;
    }
    Ok(())
}

// A key received without a provenance frame in Overview is Some("").
// Never inherit the client that happened to create the shared board.
pub fn select_window(sid: &str, wid: &str, origin: Option<&str>) -> App<()> {
    select_destination(sid, Some(wid), origin)
}

pub fn select_destination(sid: &str, wid: Option<&str>, origin: Option<&str>) -> App<()> {
    let initial = std::env::var("REX_CLIENT").ok();
    let clients = rex_json(&["client", "ls", "-s", &block(), "--json"])?;
    let connected: Vec<_> = list(&clients["clients"])
        .iter()
        .filter(|c| {
            c["info"]["kind"] == "app" && c.get("connection_state").is_none_or(|s| s == "connected")
        })
        .filter_map(|c| c["client_id"].as_str())
        .collect();
    let id = origin
        .or(initial.as_deref())
        .or({
            if let [one] = connected.as_slice() {
                Some(*one)
            } else {
                None
            }
        })
        .filter(|c| connected.contains(c))
        .ok_or("No connected initiating Rex app. Select the tab on your device.")?;
    let session = format!("session_id={sid}");
    let window = wid.map(|w| format!("window_id={w}"));
    let mut args = vec!["-C", id, "do", "session.select", &session];
    if let Some(w) = &window {
        args.push(w);
    }
    rex(&args)?;
    Ok(())
}

pub fn open_board(pid: &str, client: Option<&str>) -> App<()> {
    let p = db::edit(|data| {
        let p = db::current(data, pid)?;
        overview(p)?;
        Ok(p.clone())
    })?;
    select_window(field(&p, "sid")?, field(&p, "overview")?, client)
}
