use super::*;
use registry as db;
use support::*;

pub const HELP: &str = "Usage: rex-project COMMAND [ARGS...]
  init NAME | rename NAME | projects | restore PROJECT
  overview | board | status [--compact] [--active] | tasks | show TASK | agent TASK
  claims --mine
  new [--advanced] | lead [--advanced]
  plan NAME PROMPT [--repo REPO] [--base REF] [--after TASK]... [--no-context]
  deps TASK [--after TASK|ready:TASK]... [--clear]
  revise TASK PROMPT [--base REF] | launch TASK... [--override]
  claim-tree TASK
  bring SESSION WINDOW [NAME] | detach TASK
  brief [--notes-only] | edit | update MESSAGE | decide MESSAGE | handoff [NOTE]
  decide REVIEW invariant|scope|exclusion|decision|defer TOPIC STATEMENT RATIONALE [TASK]
  ready | claim TASK [--override] | release TASK | complete TASK
  rebase --resolved REQUEST_ID FULL_PUSHED_SHA
  rebase [--request] [TASK...] | rebase --impact TASK | rebase [--abort | --resume] REQUEST_ID
  reviews [ID | --pr NUMBER_OR_URL [--full | --handoff]] | cancel-review ID | review-ready ID HEAD_SHA
  review-plan ID S1 new NAME DETAILS | extend TASK DETAILS | link TASK | defer REASON
  ack-review ID | dismiss-review ID
  discuss ID FINDING clarify|alternative|disagree|accept EVIDENCE";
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
        return registry_cli::run(cmd, &V::Null, rest);
    }
    if cmd == "_close" && rest.is_empty() {
        let mut ui = terminal::interactive()
            .then(terminal::Screen::new)
            .transpose()?;
        close::confirm(ui.as_mut(), None)?;
        return Ok(());
    }
    if cmd == "_finish" {
        rustix::process::setsid()?;
    }
    let here = identity()?;
    let (sid, wid) = (field(&here, "session_id")?, field(&here, "window_id")?);
    match cmd.as_str() {
        "_finish" => {
            let notice = close::finish(sid, wid, rest)?;
            if !notice.is_empty() {
                println!("{notice}");
            }
            Ok(())
        }
        "show" | "brief" | "update" | "decide" | "ready" | "claim-tree" | "claim" | "release"
        | "complete" => registry_cli::run(cmd, &here, rest),
        _ => command(cmd, rest, &here),
    }
}

fn command(cmd: &str, argv: &[String], here: &V) -> App<()> {
    let (sid, wid) = (field(here, "session_id")?, field(here, "window_id")?);
    let (flags, values): (&[&str], &[&str]) = match cmd {
        "new" | "lead" => (&["--advanced"], &[]),
        "status" | "tasks" => (&["--active", "--compact"], &[]),
        "claims" => (&["--mine"], &[]),
        "launch" => (&["--override"], &[]),
        "deps" => (&["--clear"], &["--after"]),
        "plan" => (&["--no-context"], &["--repo", "--base", "--after"]),
        "rebase" => (
            &["--request", "--abort", "--resume", "--impact", "--resolved"],
            &[],
        ),
        "reviews" => (&["--full", "--handoff"], &["--pr"]),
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
    if matches!(cmd, "init" | "overview" | "board" | "new") {
        if let Err(e) = daemon::start(p, false) {
            eprintln!("Background reviews unavailable: {e}");
        }
    }
    match (cmd, words) {
        ("init", [_]) | ("overview", []) => {
            if cmd != "overview" || p["overview"] != wid {
                navigation::open_board(pid, None)?
            }
        }
        ("_mention", [block, pid]) => mentions::pick(p, sid, wid, BlockId(block), pid.parse()?)?,
        ("new" | "lead", []) => {
            if cmd == "new" {
                db::edit(|data| navigation::overview(db::current(data, pid)?))?;
            }
            tasks::ask_task(p, false, cmd == "lead", wid, args.has("--advanced"), None)?;
        }
        ("prompt", []) => println!(
            "{}",
            handoff::launch_prompt(p, wid, field(here, "block_id")?)?
        ),
        ("rebase", words) if args.has("--resolved") => {
            let [id, sha] = words else {
                return Err("Expected request ID and full pushed SHA".into());
            };
            if ["--resume", "--abort", "--request", "--impact"]
                .iter()
                .any(|flag| args.has(flag))
            {
                return Err("Use --resolved alone".into());
            }
            rebase::resolved(p, here, id, sha)?
        }
        ("rebase", [name])
            if args.has("--impact")
                && !args.has("--request")
                && !args.has("--abort")
                && !args.has("--resume") =>
        {
            rebase::impact(p, name)?
        }
        ("rebase", [id])
            if args.has("--resume") != args.has("--abort")
                && !args.has("--request")
                && !args.has("--impact") =>
        {
            rebase::control(p, id, args.has("--resume"))?
        }
        ("rebase", names)
            if !args.has("--resume") && !args.has("--abort") && !args.has("--impact") =>
        {
            rebase::cli(p, names, args.has("--request"))?
        }
        ("reviews", [] | [_]) => {
            match (
                args.get("--pr"),
                words,
                args.has("--full"),
                args.has("--handoff"),
            ) {
                (None, _, false, false) => reviews::cli(pid, words.first().copied())?,
                (Some(pr), [], false, false) => {
                    reviews::history::show(p, pr, reviews::history::View::Timeline)?
                }
                (Some(pr), [], true, false) => {
                    reviews::history::show(p, pr, reviews::history::View::Full)?
                }
                (Some(pr), [], false, true) => {
                    reviews::history::show(p, pr, reviews::history::View::Handoff)?
                }
                _ => return Err(HELP.into()),
            }
        }
        ("review-plan", [key, finding, action @ ..]) => {
            println!("{}", reviews::backlog::run(p, here, key, finding, action)?);
        }
        ("discuss", [key, finding, intent, evidence]) => {
            reviews::discussion::run(p, here, key, finding, intent, evidence)?
        }
        ("ack-review", [key]) => {
            reviews::incidents::resolve(p, here, key, reviews::incidents::Decision::Acknowledged)?
        }
        ("dismiss-review", [key]) => {
            reviews::incidents::resolve(p, here, key, reviews::incidents::Decision::Dismissed)?
        }
        ("review-ready", [key, head]) => reviews::auto::signal(p, here, key, head)?,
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
        ("deps", [name]) => {
            let after = args.all("--after");
            if args.has("--clear") && !after.is_empty() {
                return Err(HELP.into());
            }
            if args.has("--clear") || !after.is_empty() {
                dependencies::replace(pid, name, after, None)?
            }
            let current = db::data()?;
            let p = &current[pid];
            println!(
                "{}",
                dependencies::inspect(list(&p["tasks"]), db::task(p, name)?)?
            );
        }
        ("launch", [_, ..]) => {
            let mode = if args.has("--override") {
                if words.len() != 1 {
                    return Err("Override one task at a time".into());
                }
                dependencies::Start::Override
            } else {
                dependencies::Start::Normal
            };
            for (i, name) in words.iter().enumerate() {
                tasks::launch(pid, name, i + 1 == words.len(), wid, None, mode)?;
                if mode == dependencies::Start::Override {
                    let data = db::data()?;
                    println!(
                        "{}",
                        dependencies::inspect(
                            list(&data[pid]["tasks"]),
                            db::task(&data[pid], name)?
                        )?
                    );
                }
            }
        }
        ("bring", [source, window, rest @ ..]) if rest.len() <= 1 => {
            membership::transfer(pid, source, window, rest.first().copied(), "")?
        }
        ("detach", [name]) => membership::detach(pid, name)?,
        ("board", []) => board::start(pid, sid)?,
        ("claims", []) if args.has("--mine") => {
            let task = db::by_window(p, wid);
            if task.is_null() {
                return Err("Run claims --mine inside a project task".into());
            }
            let claims = db::outstanding(p, task);
            if !yes(&claims) {
                println!("No outstanding claims.");
            }
            for plan in claims.as_object().ok_or("Invalid claims")?.values() {
                println!("{}", string(plan));
            }
        }
        ("status" | "tasks", []) => {
            use session_rows::StatusView::*;
            let view = if args.has("--active") {
                Active
            } else if args.has("--compact") {
                Compact
            } else {
                Full
            };
            session_rows::status(p, view)?;
        }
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
