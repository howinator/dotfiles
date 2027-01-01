//! rex-agent CLI. Preserve the last durable phase on any post-send error,
//! including failures writing a response to a closed pipe.
use super::*;
use std::path::Path;
use support::*;

const USAGE: &str = "Usage: rex-agent list [--json]
       rex-agent inspect TARGET
       rex-agent send TARGET (MESSAGE | --file PATH) [--dry-run | --wait]
       rex-agent status [DELIVERY_ID]

TARGET is an exact title, --thread UUID or --pane BLOCK.
--file copies Markdown privately and asks for acknowledgement only.
--wait polls for a matching user turn for up to 15 seconds.";

fn describe(pane: &V) -> V {
    let mut out = json!({});
    for k in ["thread", "title", "block_id", "session_id", "pid", "state"] {
        out[k] = pane[k].clone()
    }
    out
}

fn request(argv: &[String], attempt: &mut Option<delivery::Attempt>) -> App<String> {
    let mut args = Args::parse(
        argv,
        &["--json", "--dry-run", "--wait", "--help", "-h"],
        &["--thread", "--pane", "--file"],
    )?;
    if args.has("--help") || args.has("-h") {
        return usage::command(usage::Surface::Cli, "help", || Ok(USAGE.to_owned()));
    }
    if args.words.is_empty() {
        return Err(USAGE.into());
    }
    let action = args.words.remove(0);
    let (thread, pane) = (args.get("--thread"), args.get("--pane"));
    let (dry, wait, source) = (
        args.has("--dry-run"),
        args.has("--wait"),
        args.get("--file").map(Path::new),
    );
    let explicit = thread.is_some() || pane.is_some();
    let sending = action == "send";
    if !matches!(action, "list" | "inspect" | "send" | "status")
        || (thread.is_some() && pane.is_some())
        || (wait && dry)
        || (!sending && (wait || dry || source.is_some()))
        || (explicit && matches!(action, "list" | "status"))
    {
        return Err(USAGE.into());
    }
    let binding =
        usage::lookup(usage::Surface::Agent, if dry { "dry-run" } else { action }).ok_or(USAGE)?;
    usage::dispatch(binding, || {
        delivery::expire()?;
        if action == "status" {
            if args.words.len() > 1 {
                return Err("Use status [DELIVERY_ID]".into());
            }
            return Ok(delivery::history(args.words.first().copied())?.to_string());
        }
        let target = if action != "list" && !explicit {
            if args.words.first().is_none_or(|s| s.is_empty()) {
                return Err("Specify an exact title, --thread UUID or --pane BLOCK".into());
            }
            args.words.remove(0)
        } else {
            ""
        };
        if args.words.len() != usize::from(sending && source.is_none()) {
            return Err(USAGE.into());
        }
        let mut data = sessions(true)?;
        routing::all(&mut data, false)?;
        let panes = list(&data)
            .iter()
            .flat_map(|s| list(&s["panes"]))
            .filter(|p| yes(&p["codex"]));
        if action == "list" {
            let rows: Vec<_> = panes.map(describe).collect();
            if args.has("--json") {
                return Ok(json!(rows).to_string());
            }
            return Ok(rows
                .iter()
                .map(|row| {
                    format!(
                        "{} {} {} {}",
                        string(&row["state"]),
                        string(&row["block_id"]),
                        row["thread"].as_str().unwrap_or("-"),
                        row["title"].as_str().unwrap_or("(unverified)")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"));
        }
        let matches: Vec<_> = panes
            .filter(|p| {
                if let Some(t) = thread {
                    return p["thread"] == t;
                }
                if let Some(id) = pane {
                    return p["id"] == id;
                }
                ["title", "thread", "id"]
                    .iter()
                    .any(|key| p[*key] == target)
            })
            .collect();
        let &[p] = matches.as_slice() else {
            return Err(format!(
                "Expected one exact match. Candidates {}",
                json!(matches.into_iter().map(describe).collect::<Vec<_>>())
            )
            .into());
        };
        if !yes(&p["thread"]) {
            return Err(
            "Cannot verify the active writer. Check the conversation and any pending input in Rex."
                .into(),
        );
        }
        let mut result = describe(p);
        if sending {
            *attempt = Some(delivery::Attempt::new(
                p,
                args.words.first().copied().unwrap_or_default(),
                source,
            )?)
        }
        let text = attempt.as_ref().map(|a| a.text.clone());
        let mode = if dry || !sending {
            delivery::Mode::Probe(text.as_deref())
        } else {
            delivery::Mode::Recorded(attempt.as_mut().ok_or("Missing delivery record")?)
        };
        let width = delivery::deliver(p, mode, |_| Ok(()))?;
        if let Some(width) = width {
            extend(&mut result, json!({"status":"ready","max_cells":width}))
        } else {
            let a = attempt.as_mut().ok_or("Missing delivery record")?;
            a.outcome(if wait { 76 } else { 11 })?;
            extend(&mut result, a.summary());
        }
        Ok(result.to_string())
    })
}

fn output(text: &str) -> App<()> {
    if !text.is_empty() {
        let mut out = io::stdout().lock();
        writeln!(out, "{text}")?;
        out.flush()?;
    }
    Ok(())
}

pub fn run(args: &[String]) -> i32 {
    let mut attempt = None;
    let Err(error) = request(args, &mut attempt).and_then(|s| output(&s)) else {
        return 0;
    };
    let mut msg = error.to_string();
    let mut result = if let Some(attempt) = attempt.filter(|a| a.started()) {
        attempt.summary()
    } else {
        let checking = args.iter().any(|a| a == "status");
        let status = if checking { "unavailable" } else { "rejected" };
        let mut code = status;
        for name in [
            "side_chat",
            "unsupported_layout",
            "existing_draft",
            "likely_draft",
            "ambiguous_prompt",
            "needs_input",
        ] {
            if let Some(reason) = msg.strip_prefix(&format!("{name}: ")) {
                code = name;
                msg = reason.to_owned();
                break;
            }
        }
        json!({"status":status,"code":code,"safe_to_retry":!checking})
    };
    result["error"] = json!(msg);
    if output(&result.to_string()).is_err() {
        let _ = writeln!(io::stderr(), "{result}");
    }
    1
}
