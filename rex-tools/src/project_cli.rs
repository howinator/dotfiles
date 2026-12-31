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
            &script("rex-tools"),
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

fn basic(cmd: &str, here: &V, argv: &[String]) -> App<()> {
    let mut args = json!({"cmd":cmd,"root":db::root(),"sid":here["session_id"],"window":here["window_id"],"id":uid(),"at":now() as u64});
    match (cmd, argv) {
        ("projects" | "brief" | "ready", []) => (),
        ("show" | "claim" | "release" | "complete", [task]) => args["task"] = json!(task),
        ("update" | "decide", [msg]) => args["message"] = json!(msg),
        _ => return Err(format!("Invalid arguments for {cmd}").into()),
    }
    let result = db::run(&args)?;
    if cmd == "projects" {
        for line in list(&result) {
            println!("{}", string(line))
        }
    } else if cmd == "show" {
        println!("{result:#}")
    } else if !result.is_null() {
        println!("{}", string(&result))
    }
    Ok(())
}

const HELP: &str = "Usage: rex-project COMMAND [ARGS...]
  init NAME | rename NAME | projects | restore PROJECT
  overview | board | status | tasks | show TASK | agent TASK
  new [--advanced] | lead [--advanced]
  plan NAME PROMPT [--repo REPO] [--base REF] [--after TASK]... [--no-context]
  revise TASK PROMPT [--base REF] | launch TASK...
  bring SESSION WINDOW [NAME] | detach TASK
  brief | edit | update MESSAGE | decide MESSAGE | handoff [NOTE]
  ready | claim TASK | release TASK | complete TASK
  reviews [ID] | cancel-review ID";
pub fn run(argv: &[String]) -> App<()> {
    if argv
        .iter()
        .take_while(|s| s.as_str() != "--")
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        println!("{HELP}");
        return Ok(());
    }
    let (cmd, rest) = argv.split_first().ok_or(HELP)?;
    if cmd == "restore" {
        let [pid] = rest else {
            return Err("Use restore PROJECT_ID".into());
        };
        return membership::restore(pid);
    }
    if cmd == "projects" {
        return basic(cmd, &V::Null, rest);
    }
    if cmd == "_finish" {
        rustix::process::setsid()?;
    }
    let here = identity()?;
    let (sid, wid) = (field(&here, "session_id")?, field(&here, "window_id")?);
    match cmd.as_str() {
        "_close" if rest.is_empty() => {
            let mut ui = terminal::interactive()
                .then(terminal::Screen::new)
                .transpose()?;
            close::confirm(ui.as_mut(), sid, wid, true)?;
            Ok(())
        }
        "_finish" => close::finish(sid, wid, rest),
        "show" | "brief" | "update" | "decide" | "ready" | "claim" | "release" | "complete" => {
            basic(cmd, &here, rest)
        }
        _ => command(cmd, rest, &here),
    }
}

// A key received without a provenance frame in Overview is Some("").
// Never inherit the client that happened to create the shared board.
pub fn select_window(sid: &str, wid: &str, origin: Option<&str>) -> App<()> {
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
    rex(&[
        "-C",
        id,
        "do",
        "session.select",
        &format!("session_id={sid}"),
        &format!("window_id={wid}"),
    ])?;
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

fn command(cmd: &str, argv: &[String], here: &V) -> App<()> {
    let (sid, wid) = (field(here, "session_id")?, field(here, "window_id")?);
    let (flags, values): (&[&str], &[&str]) = match cmd {
        "new" | "lead" => (&["--advanced"], &[]),
        "plan" => (&["--no-context"], &["--repo", "--base", "--after"]),
        "revise" => (&[], &["--base"]),
        _ => (&[], &[]),
    };
    let args = Args::parse(argv, flags, values)?;
    let words = &args.words[..];
    let data = if matches!(cmd, "prompt" | "board") {
        db::edit(|data| Ok(data.clone()))?
    } else {
        db::data()?
    };
    let p = db::lookup(&data, sid);
    let promoted;
    let p = if p.is_null() && matches!((cmd, words), ("init", [_]) | ("new" | "overview", [])) {
        promoted = membership::promote(here, words.first().copied())?;
        &promoted
    } else {
        p
    };
    if !yes(p) {
        return Err("Use rex-project init NAME from a task first".into());
    }
    let pid = field(p, "id")?;
    match (cmd, words) {
        ("init", [_]) | ("overview", []) => {
            if cmd != "overview" || p["overview"] != wid {
                open_board(pid, None)?
            }
        }
        ("new" | "lead", []) => {
            if cmd == "new" {
                db::edit(|data| overview(db::current(data, pid)?))?;
            }
            tasks::ask_task(p, false, cmd == "lead", wid, args.has("--advanced"), None)?;
        }
        ("prompt", []) => println!(
            "{}",
            handoff::launch_prompt(p, wid, field(here, "block_id")?)?
        ),
        ("reviews", [] | [_]) => reviews::cli(pid, words.first().copied())?,
        ("cancel-review", [key]) => println!("{}", reviews::cancel(pid, key)?),
        ("agent", [name]) => println!("{}", roles::address(p, name)?),
        ("handoff", [] | [_]) => handoff::save(p, wid, words.first().copied().unwrap_or_default())?,
        ("plan", [name, prompt]) => {
            let request = tasks::Plan {
                name: Some(name),
                prompt,
                repo: args.get("--repo").unwrap_or(field(p, "repo")?),
                base: args.get("--base"),
                deps: args.all("--after"),
                lead: false,
                context: !args.has("--no-context"),
            };
            println!("{}", request.save(pid)?);
        }
        ("revise", [name, text]) => {
            tasks::revise(pid, name, text, args.get("--base").unwrap_or_default())?
        }
        ("launch", [_, ..]) => {
            for (i, name) in words.iter().enumerate() {
                tasks::launch(pid, name, i + 1 == words.len(), wid, None)?;
            }
        }
        ("bring", [source, window, rest @ ..]) if rest.len() <= 1 => {
            membership::transfer(pid, source, window, rest.first().copied(), "")?
        }
        ("detach", [name]) => membership::detach(pid, name)?,
        ("board", []) => board::start(pid, sid)?,
        ("status" | "tasks", []) => session_rows::status(p)?,
        ("edit", []) => tasks::editor(p)?,
        ("rename", [name]) => {
            if !db::valid_name(name) {
                return Err("Use a short project name".into());
            }
            db::edit(|data| {
                let current = db::current(data, pid)?;
                let thread = std::env::var("CODEX_THREAD_ID").unwrap_or_default();
                if current["sid"] != sid
                    || current["overview"] != wid && !db::is_owner(current, wid, &block(), &thread)
                {
                    return Err("Only the project owner or Overview can rename a project".into());
                }
                current["name"] = json!(name);
                Ok(())
            })?;
            rex(&["session", "rename", sid, name])?;
        }
        _ => return Err(format!("Unknown command or invalid arguments for {cmd}").into()),
    }
    Ok(())
}
