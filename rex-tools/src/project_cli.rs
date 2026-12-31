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

pub fn run(argv: &[String]) -> App<()> {
    let (cmd, rest) = argv.split_first().ok_or("Missing project command")?;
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
        _ => Err("Unknown project command".into()),
    }
}
