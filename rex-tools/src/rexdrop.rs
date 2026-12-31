//! Private, versioned interface for the separately installed outbound host.
use super::*;
use std::process::Command;
use support::*;

#[derive(serde::Serialize)]
struct Destination<'a> {
    session: &'a str,
    block: &'a str,
    pid: u64,
    name: String,
    state: &'a str,
}

fn destinations() -> App<()> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().ok_or("Missing host directory")?;
    let sessions = rex_json(&[
        "--autostart=false",
        "do",
        &dir.join("attention.lua").to_string_lossy(),
        "picker=true",
        &format!("icons={}", dir.join("status-icons.txt").display()),
        "--json",
    ])?;
    let mut result = Vec::new();
    for session in sessions.as_array().ok_or("Invalid session list")? {
        let panes: Vec<_> = list(&session["panes"])
            .iter()
            .filter(|p| p["codex"] == true && p["pid"].as_u64().is_some_and(|pid| pid > 0))
            .collect();
        for (index, pane) in panes.iter().enumerate() {
            let mut name = field(session, "label")?
                .split("  ⟦")
                .next()
                .unwrap_or_default()
                .to_owned();
            if panes.len() > 1 {
                name.push_str(&format!(" · pane {}", index + 1));
            }
            result.push(Destination {
                session: field(session, "session_id")?,
                block: field(pane, "id")?,
                pid: pane["pid"].as_u64().ok_or("Missing PID")?,
                name,
                state: field(pane, "state")?,
            });
        }
    }
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}

pub fn run(args: &[String]) -> App<()> {
    match args {
        [version, op] if version == "v1" && op == "check" => {
            println!("rexdrop v1");
            Ok(())
        }
        [version, op] if version == "v1" && op == "list" => destinations(),
        [version, op, sid, id, pid, path] if version == "v1" && op == "paste" => {
            if !valid_key(sid)
                || !path.starts_with('/')
                || !path
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"/_.-".contains(&c))
            {
                return Err("Invalid drop destination".into());
            }
            let _guard = routing::pane_lock(id)?;
            let screen = routing::inspect_drop(sid, id, pid.parse()?)?;
            if !composer::accepts_drop(&screen) {
                return Err("Waiting for an empty prompt".into());
            }
            checked(
                Command::new("rex").args(["--autostart=false", "send", "-s", sid, "-b", id]),
                Some(&format!("\x1b[200~{path} \x1b[201~")),
                5,
            )?;
            Ok(())
        }
        _ => Err("Expected rexdrop v1 list or paste SESSION BLOCK PID PATH".into()),
    }
}
