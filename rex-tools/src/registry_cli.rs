//! Local commands share registry transactions with Overview and task cleanup.
//! Keep read-only lookups free of writes. Print only after committing an edit.
use super::*;
use registry as db;
use support::*;

pub fn run(cmd: &str, here: &V, argv: &[String]) -> App<()> {
    let flags: &[&str] = if cmd == "brief" {
        &["--notes-only"]
    } else if cmd == "claim" {
        &["--override"]
    } else {
        &[]
    };
    let args = Args::parse(argv, flags, &[])?;
    let words = &args.words[..];
    if cmd == "projects" && words.is_empty() {
        let data = db::data()?;
        for p in data.as_object().unwrap().values() {
            println!(
                "{} {} {}",
                field(p, "id")?,
                field(p, "name")?,
                field(p, "sid")?
            );
        }
        return Ok(());
    }
    let (sid, wid) = (field(here, "session_id")?, field(here, "window_id")?);
    const INIT: &str = "Use rex-project init NAME from a task first";
    if let ("show", [name]) = (cmd, words) {
        let data = db::data()?;
        let p = db::lookup(&data, sid);
        if p.is_null() {
            return Err(INIT.into());
        }
        let mut task = db::task(p, name)?.clone();
        if let Some(id) = task["claimed_by"].as_str() {
            task["claimant"] = db::task(p, id)?["name"].clone();
        }
        println!("{task:#}");
        return Ok(());
    }
    let panes = match (cmd, words) {
        ("decide", [_, _, ..]) => routing::snapshot(sid)?,
        _ => V::Null,
    };
    let output = db::edit(|data| {
        let id = string(&db::lookup(data, sid)["id"]).to_owned();
        if id.is_empty() {
            return Err(INIT.into());
        }
        let p = db::current(data, &id)?;
        let index = list(&p["tasks"]).iter().position(|t| t["window"] == wid);
        match (cmd, words) {
            ("brief", []) => {
                let text = if args.has("--notes-only") {
                    let path = db::dir(p)?;
                    format!(
                        "Brief\n{}\nDecisions\n{}",
                        std::fs::read_to_string(path.join("brief.md"))?,
                        std::fs::read_to_string(path.join("decisions.md"))?
                    )
                } else {
                    db::context(p)?
                };
                if let Some(i) = index {
                    p["tasks"][i]["seen"] = p["revision"].clone();
                }
                return Ok(Some(text));
            }
            ("decide", [text]) => db::decide(p, text, index)?,
            ("decide", args) => reviews::record::decide(p, here, &panes, args)?,
            _ => {
                let i = index.ok_or("Run inside a project task")?;
                match (cmd, words) {
                    ("ready", []) => db::ready(p, i)?,
                    ("update", [text]) => db::update(p, i, text)?,
                    ("claim-tree" | "claim" | "release" | "complete", [name]) => {
                        let actor = p["tasks"][i].clone();
                        let j = db::index(p, name)?;
                        if cmd == "claim-tree" {
                            return Ok(Some(dependencies::claim_tree(p, j, &actor)?));
                        }
                        let mode = if args.has("--override") {
                            dependencies::Start::Override
                        } else {
                            dependencies::Start::Normal
                        };
                        db::assign(p, j, &actor, cmd, mode)?;
                        if mode == dependencies::Start::Override {
                            return Ok(Some(dependencies::inspect(
                                list(&p["tasks"]),
                                &p["tasks"][j],
                            )?));
                        }
                        let plan = &p["tasks"][j];
                        let label = project::label(list(&p["tasks"]), plan)?;
                        let label = if label.is_empty() { "Released" } else { &label };
                        return Ok(Some(format!("{} · {label}", field(plan, "name")?)));
                    }
                    _ => return Err(format!("Invalid arguments for {cmd}").into()),
                }
            }
        }
        Ok(None)
    })?;
    if let Some(text) = output {
        println!("{text}")
    }
    Ok(())
}
