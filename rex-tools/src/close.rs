//! Only a reviewed tab can be closed. Registry writes, cleanup and claim changes
//! happen under the project lock. Never retry a failed or uncertain mutation.
use super::*;
use close_check as check;
use registry as db;
use std::process::{Command, Stdio};
use std::time::Duration;
use support::*;
use terminal::Screen;

fn ask_owner(r: &check::Review, claims: &V) -> App<String> {
    let mut p = r.project.clone();
    let panes = routing::snapshot(&r.sid)?;
    db::remember(&mut p, list(&panes))?;
    let t = db::by_window(&p, &r.wid);
    let pane = routing::main_pane(t, list(&panes))
        .filter(|v| {
            yes(&v["thread"]) && yes(&v["pid"]) && r.reviewed[string(&v["id"])]["pid"] == v["pid"]
        })
        .ok_or("Cannot verify main agent. Use B in Overview. Tab kept open.")?;
    let message = "Review delivered work. Complete only fulfilled Rex claims. Report work left.";
    let mut attempt = delivery::Attempt::new(pane, message, None)?;
    let verify = |_: &str| -> App<()> {
        let data = db::data()?;
        let live = db::lookup(&data, &r.sid);
        let current = db::by_window(live, &r.wid);
        if live["id"] != p["id"]
            || current["id"] != t["id"]
            || current.get("main_agent") != t.get("main_agent")
            || yes(&current["finished"])
            || db::outstanding(live, current) != *claims
        {
            return Err("Task or claims changed. Review the tab again.".into());
        }
        Ok(())
    };
    match delivery::deliver(pane, delivery::Mode::Recorded(&mut attempt), verify) {
        Err(e) if !attempt.started() => {
            return Err(format!("Review not sent. Tab kept open. {e}").into())
        }
        Ok(_)
            if attempt
                .outcome(11)
                .is_ok_and(|v| v == delivery::DeliveryOutcome::Received) =>
        {
            return Ok("✓ Owner received claim review request".into())
        }
        _ => (),
    }
    Ok(format!("Unconfirmed · rex-agent status {}", attempt.key))
}

pub enum Outcome {
    Finished,
    TabOnly,
    KeptOpen(String),
}

// Overview supplies the selected tab. A floating review identifies its own
// tab only after the screen is visible, then validates the caller as usual.
pub fn confirm(mut ui: Option<&mut Screen>, selected: Option<(&str, &str)>) -> App<Outcome> {
    if let Some(screen) = ui.as_mut() {
        screen.frame()?;
        screen.put(
            1,
            2,
            "Checking worktree and active Rex panes…",
            screen.w,
            screen.paint(terminal::ACCENT),
        );
        screen.show()?;
    }
    let current = selected.is_none();
    let here;
    let (sid, wid) = match selected {
        Some(tab) => tab,
        None => {
            here = identity()?;
            (field(&here, "session_id")?, field(&here, "window_id")?)
        }
    };
    let review = check::inspect(sid, wid, current)?;
    // Keep the submitting visit active through the commit or owner request.
    // The outer review_close dispatch already captured its own origin.
    let mut view = usage::View::default();
    let answer = close_screen::confirm(&mut view, ui.as_deref_mut(), &review)?;
    let upper = answer == "Y";
    let answer = if upper { "y".to_owned() } else { answer };
    let claims = if matches!(answer.as_str(), "y" | "a") {
        db::outstanding(&review.project, &review.task)
    } else {
        json!({})
    };
    if !(matches!(answer.as_str(), "c" | "y") || answer == "a" && yes(&claims)) {
        return Ok(Outcome::KeptOpen(String::new()));
    }
    let mut resolution = "";

    if yes(&claims) {
        let choice = if answer == "y" {
            view = usage::View::default();
            close_screen::claims(
                &mut view,
                ui.as_deref_mut(),
                field(&review.task, "name")?,
                &claims,
            )?
        } else {
            answer.clone()
        };
        match choice.as_str() {
            "a" => {
                let msg =
                    usage::command(usage::Surface::Close, "a", || ask_owner(&review, &claims))?;
                if current {
                    let show = || terminal::ask(&format!("{msg} · Tab kept open. Press Enter "));
                    if let Some(screen) = ui {
                        screen.suspend(show)?;
                    } else {
                        show()?;
                    }
                }
                return Ok(Outcome::KeptOpen(msg));
            }
            "f" => {
                resolution = "complete";
            }
            "r" => {
                resolution = "release";
            }
            _ => return Ok(Outcome::KeptOpen(String::new())),
        }
    }

    let quick = answer == "y" && review.checkout.warning.is_empty();
    let mut args = vec![
        "--window".into(),
        wid.to_owned(),
        "--owner".into(),
        review.owner().to_owned(),
        "--reviewed".into(),
        review.reviewed.to_string(),
    ];
    if yes(&claims) {
        args.extend([
            "--claims".into(),
            claims.to_string(),
            "--resolution".into(),
            resolution.into(),
        ])
    }
    if upper {
        args.push("--usage-upper".into())
    }
    if quick {
        args.push("--quick".into())
    }
    if answer == "c" {
        args.push("--close-only".into())
    }
    if !review.root.is_empty() {
        args.extend(["--root".into(), review.root])
    }
    if !review.checkout.keep.is_empty() {
        args.extend(["--keep".into(), review.checkout.keep])
    }
    if !current {
        finish(sid, wid, &args)?;
    } else {
        // The floating layer receives SIGHUP with the tab. Release our cwd and
        // have a new session finish the checks and record the result.
        std::env::set_current_dir(home())?;
        let mut worker = Command::new(executable()?);
        view.handoff(&mut worker);
        let result = worker
            .args(["project", "_finish"])
            .args(args)
            .stdin(Stdio::null())
            .output()?;
        if !result.status.success() {
            let msg = String::from_utf8_lossy(&result.stderr);
            return Err(if msg.trim().is_empty() {
                "Unable to close tab".into()
            } else {
                msg.trim().to_owned().into()
            });
        }
    }
    Ok(if answer == "c" {
        Outcome::TabOnly
    } else {
        Outcome::Finished
    })
}

fn cleanup(data: &V, t: &V, root: &str) -> App<String> {
    let info = check::checkout_info(data, t, root);
    if !info.keep.is_empty() {
        return Ok(info.keep);
    }
    if check::in_use(root)? {
        std::thread::sleep(Duration::from_millis(400));
        if check::in_use(root)? {
            return Ok("another process uses it".into());
        }
    }
    let result = Command::new(checkout().join("scripts/cleanwt"))
        .args(["--safe", root])
        .current_dir(primary(root)?)
        .stdin(Stdio::null())
        .output()?;
    if !result.status.success() {
        return Err("Safe cleanup refused".into());
    }
    Ok(String::new())
}

pub fn finish(sid: &str, wid: &str, argv: &[String]) -> App<()> {
    let args = Args::parse(
        argv,
        &["--quick", "--close-only", "--usage-upper"],
        &[
            "--root",
            "--window",
            "--owner",
            "--keep",
            "--reviewed",
            "--claims",
            "--resolution",
        ],
    )?;
    if !args.words.is_empty() || args.get("--window") != Some(wid) {
        return Err("Tab changed".into());
    }
    let owner = args.get("--owner").ok_or("Missing owner")?;
    let reviewed =
        serde_json::from_str::<V>(args.get("--reviewed").ok_or("Missing reviewed panes")?)?;
    let claims = serde_json::from_str::<V>(args.get("--claims").unwrap_or("{}"))?;
    let resolution = args.get("--resolution").unwrap_or_default();
    let close_only = args.has("--close-only");
    let root = args.get("--root").unwrap_or_default();
    let mut keep = args.get("--keep").unwrap_or_default().to_owned();
    if !root.is_empty() && absolute(root).is_ok_and(|path| path != root) {
        return Err("Checkout changed".into());
    }
    // The floating layer can disappear on close. The worker which commits
    // the transition owns the single receipt, after the registry lock drops.
    let key = match (close_only, resolution) {
        (true, _) => "c",
        (false, "complete") => "f",
        (false, "release") => "r",
        (false, _) if args.has("--usage-upper") => "Y",
        (false, _) => "y",
    };
    let commit = || {
        db::edit(|data| {
            let p = db::lookup(data, sid);
            let task = db::by_window(p, wid);
            let pid = string(&p["id"]).to_owned();
            let id = string(&task["id"]).to_owned();
            let mut tabs = windows(sid)?;
            if owner != task["id"].as_str().or(p["id"].as_str()).unwrap_or("-") {
                return Err("Task changed".into());
            }
            if tabs.get(wid).is_none()
                || p["overview"] == wid
                || (yes(p) && string(&task["root"]) != root)
            {
                return Err("Tab or checkout changed".into());
            }
            if yes(task) && !close_only {
                if db::outstanding(p, task) != claims
                    || (yes(&claims) && !matches!(resolution, "complete" | "release"))
                {
                    return Err("Claims changed. Review the tab again.".into());
                }
                // Validate the selected operation now. Journal it only after
                // receiving a successful close response.
                for plan in list(&p["tasks"])
                    .iter()
                    .filter(|t| claims.get(string(&t["id"])).is_some())
                {
                    project::claim(list(&p["tasks"]), plan, task, resolution)?;
                }
            }
            if args.has("--quick") && !check::warning(root).is_empty() {
                return Err("Git status changed. Review the tab again.".into());
            }
            if yes(p) && tabs.as_object().unwrap().len() == 1 {
                check::revalidate(sid, wid, &reviewed, &tabs[wid])?;
                let current = db::current(data, &pid)?;
                navigation::overview(current)?;
                tabs = windows(sid)?;
                let board = field(current, "overview")?;
                if tabs.get(board).is_none() || board == wid {
                    return Err("Could not preserve Overview".into());
                }
            }
            check::revalidate(sid, wid, &reviewed, &tabs[wid])?;
            rex(&["window", "close", "-s", sid, wid])?;
            if close_only {
                if !id.is_empty() {
                    let p = db::current(data, &pid)?;
                    let i = db::index(p, &id)?;
                    remove(&mut p["tasks"][i], "window");
                    let message = format!(
                        "Closed tab for {} · task kept open",
                        string(&p["tasks"][i]["name"])
                    );
                    db::record(p, &message)?;
                }
                return Ok(());
            }
            if keep.is_empty() {
                let task = db::by_window(db::lookup(data, sid), wid);
                keep = cleanup(data, task, root).unwrap_or_else(|_| "cleanup unavailable".into())
            }
            if !id.is_empty() {
                let p = db::current(data, &pid)?;
                let i = db::index(p, &id)?;
                let actor = p["tasks"][i].clone();
                for key in claims.as_object().ok_or("Invalid claims")?.keys() {
                    db::change_claim(p, db::index(p, key)?, &actor, resolution)?;
                }
                let t = &mut p["tasks"][i];
                t["finished"] = json!("finished");
                t["lead"] = json!(false);
                remove(t, "window");
                let mut message = format!("Finished {}", string(&t["name"]));
                if !keep.is_empty() {
                    message.push_str(&format!(" · kept {root} ({keep})"))
                }
                db::record(p, &message)?;
            }
            Ok(())
        })
    };
    usage::command(usage::Surface::Close, key, commit)
}
