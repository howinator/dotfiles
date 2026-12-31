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
    Finished(String),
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
            close_screen::claims(&mut view, ui.as_deref_mut(), &review, &claims)?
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
    args.extend(["--checkout".into(), review.checkout.identity]);
    let notice = if !current {
        finish(sid, wid, &args)?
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
        let notice = String::from_utf8_lossy(&result.stdout).trim().to_owned();
        if !notice.is_empty() {
            println!("{notice}");
        }
        notice
    };
    Ok(if answer == "c" {
        Outcome::TabOnly
    } else {
        Outcome::Finished(notice)
    })
}

// Keep the lifecycle hook, but never invoke the force, permissions merge
// or branch deletion paths of interactive cleanwt.
fn destroy_hook(repo: &str, root: &str) -> App<()> {
    use rustix::fs::{open, Mode, OFlags};
    use std::io::{Read, Write};
    use std::os::unix::fs::MetadataExt;
    let defines_hook = regex::Regex::new(r"(?m)^(function )?ondestroy[ \t]*\(")?;
    for dir in [root, repo] {
        let path = std::path::Path::new(dir).join(".tmux-window.sh");
        let fd = match open(
            &path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        ) {
            Err(rustix::io::Errno::NOENT) => continue,
            result => result.map_err(|_| "cannot safely open destroy hook")?,
        };
        let mut file = std::fs::File::from(fd);
        if !file.metadata()?.is_file() {
            return Err("unsafe destroy hook".into());
        }
        let mut script = String::new();
        file.read_to_string(&mut script)?;
        if defines_hook.is_match(&script) {
            // Bash must execute a main script in the hook's directory. Sourcing
            // breaks dispatch guards and /dev/stdin breaks sibling imports.
            // Snapshot the bytes already opened without following links, never
            // reopen the original name. Remove our copy before rechecking Git.
            let mut snapshot = tempfile::Builder::new()
                .prefix(".rex-ondestroy-")
                .suffix(".sh")
                .tempfile_in(dir)
                .map_err(|e| {
                    format!("cannot stage destroy hook beside {} ({e})", path.display())
                })?;
            // Only the hook knows whether its cleanup actually completed.
            // Neither exit zero nor a Bash RETURN trap distinguishes success
            // from a skipped body or a failure handled by the dispatcher.
            let receipt = token(16);
            writeln!(
                snapshot,
                r#"readonly __rex_destroy_root="$2"
rex_destroy_complete() {{
    local previous=$? probe=0
    [[ $previous == 0 && ${{FUNCNAME[1]-}} == ondestroy && $# == 1 && $1 == "$__rex_destroy_root" && $BASH_SUBSHELL == 0 ]] || return 1
    # Bash can report -e while ignoring it throughout a conditional call.
    # Test errexit and pipefail together. Testing the child directly
    # with "if" or "||" would itself suppress errexit, so wait separately.
    ( (exit 73) | :; exit 0 ) &
    wait "$!" || probe=$?
    [[ $probe == 73 ]] || return 1
    builtin printf "\0%s\0" "{receipt}" >&2
}}"#
            )?;
            snapshot.write_all(script.as_bytes())?;
            // The hook may move the checkout or replace its own script.
            // Don't let path-based cleanup on Drop unlink a replacement.
            let original = snapshot.as_file().metadata()?;
            snapshot.disable_cleanup(true);
            let verify_copy = || -> App<()> {
                let current = snapshot.path().symlink_metadata()?;
                if !current.is_file()
                    || current.dev() != original.dev()
                    || current.ino() != original.ino()
                {
                    return Err("temporary destroy hook was replaced".into());
                }
                Ok(())
            };
            verify_copy()?;
            let result = capture(
                Command::new("bash")
                    .current_dir(repo)
                    // A failed source followed by a successful command must
                    // not authorize removal.
                    .args(["-e", "-o", "pipefail"])
                    .arg(snapshot.path())
                    .args(["ondestroy", root]),
                None,
                30,
            );
            verify_copy()?;
            snapshot
                .close()
                .map_err(|e| format!("cannot remove temporary destroy hook ({e})"))?;
            let result = result.map_err(|e| format!("destroy hook failed ({e})"))?;
            if !result.status.success() {
                return Err(format!("destroy hook failed ({})", result.status).into());
            }
            if !result.err.contains(&format!("\0{receipt}\0")) {
                return Err(
                    "ondestroy did not confirm cleanup · check the hook and rex_destroy_complete"
                        .into(),
                );
            }
        } else {
            // A script may source its functions or be a legacy create-only
            // script. Never run an unknown entry point or assume no cleanup.
            return Err(format!("cannot verify ondestroy in {}", path.display()).into());
        }
        break;
    }
    Ok(())
}

fn cleanup(
    data: &V,
    t: &V,
    root: &str,
    expected: &str,
    sid: &str,
    wid: &str,
) -> App<Option<String>> {
    let verify = || -> App<()> {
        if expected.is_empty() || absolute(root)? != root {
            return Err("checkout changed".into());
        }
        for session in sessions(false)?.as_array().ok_or("missing sessions")? {
            for pane in session["panes"].as_array().ok_or("missing panes")? {
                if (session["session_id"] != sid || pane["window"] != wid)
                    && check::under(string(&pane["cwd"]), root)
                {
                    return Err("shared with another tab".into());
                }
            }
        }
        let in_use = || {
            check::in_use(root)
                .map_err(|_| "cannot verify open files and working directories · check lsof")
        };
        if in_use()? {
            std::thread::sleep(Duration::from_millis(400));
            if in_use()? {
                return Err(
                    "another process uses it · close open files and leave the directory".into(),
                );
            }
        }
        let info = check::checkout_info(data, t, root);
        if !info.keep.is_empty() {
            return Err(info.keep.into());
        }
        if info.identity != expected {
            return Err("checkout changed since review".into());
        }
        Ok(())
    };
    verify()?;
    let repo = primary(root)?;
    let hook = destroy_hook(&repo, root);
    // Report any files or changes left behind even by an unconfirmed hook.
    verify()?;
    hook?;
    check::with_removal_index(root, &repo, t, expected, |mut git| {
        close_recovery::isolated(&repo, root, |moved| {
            // Don't time out halfway through a large deletion. Let Git perform its
            // own lock and dirtiness checks without force or a filesystem fallback.
            let result = git
                .args(["worktree", "remove", "--", moved])
                .stdin(Stdio::null())
                .output()?;
            if !result.status.success() {
                let diagnostic = String::from_utf8_lossy(&result.stderr);
                let reason: String = diagnostic
                    .lines()
                    .next()
                    .unwrap_or("no diagnostic")
                    .split(", use --force")
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .take(180)
                    .collect();
                return Err(
                    format!("git worktree remove failed ({}), {reason}", result.status).into(),
                );
            }
            Ok(())
        })
    })
}

pub fn finish(sid: &str, wid: &str, argv: &[String]) -> App<String> {
    let args = Args::parse(
        argv,
        &["--quick", "--close-only", "--usage-upper"],
        &[
            "--root",
            "--window",
            "--owner",
            "--keep",
            "--checkout",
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
                    project::claim(
                        list(&p["tasks"]),
                        plan,
                        task,
                        resolution,
                        dependencies::Start::Normal,
                    )?;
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
                    db::task_event(p, i, &message)?;
                }
                return Ok(String::new());
            }
            let mut recovery = None;
            if keep.is_empty() && !root.is_empty() {
                let task = db::by_window(db::lookup(data, sid), wid);
                match cleanup(
                    data,
                    task,
                    root,
                    args.get("--checkout").unwrap_or_default(),
                    sid,
                    wid,
                ) {
                    Ok(message) => recovery = message,
                    Err(e) => keep = e.to_string(),
                }
            }
            let notice = if let Some(message) = recovery {
                message
            } else if root.is_empty() || keep.is_empty() {
                String::new()
            } else {
                let root = check::display_root(root);
                terminal::clean(&format!("Kept worktree · {keep} · {root} · Review git status --ignored, save work and retry git worktree remove when unused"))
            };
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
                if !notice.is_empty() {
                    t["cleanup_warning"] = json!(notice);
                    message.push_str(&format!(" · {notice}"))
                }
                db::task_event(p, i, &message)?;
            }
            Ok(notice)
        })
    };
    usage::command(usage::Surface::Close, key, commit)
}
