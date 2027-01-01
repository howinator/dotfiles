//! Read-only close preflight. The result describes the review screen only.
//! Closing a tab and removing a checkout each require fresh evidence.
use super::*;
use registry as db;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;
use support::*;

pub struct Checkout {
    pub branch: String,
    pub keep: String,
    pub warning: String,
}

fn managed(root: &str) -> bool {
    let dir = home().join(".worktrees");
    let dir = dir.canonicalize().unwrap_or(dir);
    Path::new(root) != dir && Path::new(root).starts_with(dir)
}

fn under(path: &str, root: &str) -> bool {
    if path.is_empty() || root.is_empty() {
        return false;
    }
    let path = Path::new(path);
    path.starts_with(root) || path.canonicalize().is_ok_and(|p| p.starts_with(root))
}

fn live_link(root: &str) -> App<Option<String>> {
    let mut dirs: Vec<_> = [
        ".config/rex",
        ".shell",
        ".local/bin",
        ".agents/skills/rex-project",
        ".agents/skills/rex-project/agents",
    ]
    .iter()
    .map(|s| home().join(s))
    .collect();
    dirs.push(checkout().join(".config/rex"));
    for dir in dirs {
        if !dir.try_exists()? {
            continue;
        }
        for item in dir.read_dir()? {
            let item = item?;
            if !item.file_type()?.is_symlink() {
                continue;
            }
            let path = item.path();
            let target = path.read_link()?;
            let linked = dir.join(target);
            if under(linked.to_str().ok_or("Cannot verify linked path")?, root) {
                return Ok(Some(format!("live link from {}", path.display())));
            }
        }
    }
    Ok(None)
}

fn keep_reason(
    data: &V,
    task: &V,
    root: &str,
    branch: &str,
    top: &str,
    repo: App<String>,
) -> App<String> {
    if !managed(root) {
        return Ok("not a managed worktree".into());
    }
    let repo = repo?;
    if top != root || absolute(&repo)? == root {
        return Ok("not a linked checkout".into());
    }
    if branch.is_empty() {
        return Ok("detached HEAD".into());
    }
    if yes(task) && (task["repo"] != repo || task["branch"] != branch) {
        return Ok("checkout changed".into());
    }
    for p in data.as_object().ok_or("Missing registry")?.values() {
        for other in p["tasks"].as_array().ok_or("Missing tasks")? {
            if (yes(task) && std::ptr::eq(other, task)) || yes(&other["finished"]) {
                continue;
            }
            if under(string(&other["root"]), root) {
                return Ok("another task uses it".into());
            }
            if yes(task)
                && other["repo"] == task["repo"]
                && other["base"] == task["branch"]
                && !yes(&other["root"])
            {
                return Ok("a planned task needs this branch".into());
            }
        }
    }
    Ok(live_link(root)?.unwrap_or_default())
}

// The quick confirmation only guards against new changes. Review and
// cleanup must also detect ignored files so those checkouts are kept.
fn status(root: &str, include_ignored: bool) -> App<String> {
    let mut git = Command::new("git");
    git.current_dir(root).args([
        "--no-optional-locks",
        "status",
        "--porcelain",
        "--untracked-files=normal",
    ]);
    if include_ignored {
        git.arg("--ignored");
    }
    let raw = checked(&mut git, None, 6)?;
    Ok(if raw.is_empty() {
        ""
    } else if raw.lines().all(|l| l.starts_with("!! ")) {
        "Ignored files only"
    } else {
        "Uncommitted changes"
    }
    .into())
}

pub fn warning(root: &str) -> String {
    if root.is_empty() {
        return String::new();
    }
    match status(root, false) {
        Ok(msg) => msg,
        Err(_) => "Git status unavailable".into(),
    }
}

pub fn checkout_info(data: &V, task: &V, root: &str) -> Checkout {
    if root.is_empty() {
        return Checkout {
            branch: String::new(),
            keep: "not a managed worktree".into(),
            warning: String::new(),
        };
    }
    let (branch, mut keep, changes) = std::thread::scope(|scope| {
        let changes = scope.spawn(|| status(root, true));
        let repo = scope.spawn(|| primary(root));
        // Ask Git for the exact root and full ref together. Never infer the
        // active branch from the directory name or an ambiguous short ref.
        let head = git(
            root,
            &[
                "rev-parse",
                "--show-toplevel",
                "--symbolic-full-name",
                "HEAD",
            ],
        );
        let (branch, keep) = match head.as_deref().ok().and_then(|s| s.rsplit_once('\n')) {
            Some((top, head)) => {
                let branch = head.strip_prefix("refs/heads/").unwrap_or_default();
                let keep = keep_reason(data, task, root, branch, top, repo.join().unwrap())
                    .unwrap_or_else(|_| "could not verify checkout".into());
                (branch.to_owned(), keep)
            }
            None => ("Unavailable".into(), "could not verify branch".into()),
        };
        (
            branch,
            keep,
            changes
                .join()
                .unwrap()
                .unwrap_or_else(|_| "Git status unavailable".into()),
        )
    });
    let warning = if changes == "Ignored files only" {
        if keep.is_empty() {
            keep = changes
        }
        String::new()
    } else {
        changes
    };
    if !warning.is_empty() {
        keep = warning.clone()
    }
    Checkout {
        branch,
        keep,
        warning,
    }
}

pub fn in_use(root: &str) -> App<bool> {
    let output = support::run(
        "lsof",
        &[
            "-nP",
            "-a",
            "-u",
            &rustix::process::getuid().as_raw().to_string(),
            "-d",
            "cwd",
            "-Fn0",
        ],
    )?;
    let mut seen = false;
    for item in output.split('\0') {
        if let Some(path) = item.strip_prefix('n').filter(|s| s.starts_with('/')) {
            seen = true;
            if under(path, root) {
                return Ok(true);
            }
        }
    }
    if !seen {
        return Err("No process directories available".into());
    }
    Ok(false)
}

fn identities(panes: &V, wid: &str) -> App<V> {
    Ok(lifecycle::identities(&json!({"panes":panes,"window":wid}))?)
}

pub fn revalidate(sid: &str, wid: &str, reviewed: &V, tab: &V) -> App<()> {
    let mut blocks = HashSet::new();
    let caller = block();
    for layer in tab["layers"].as_array().ok_or("Missing tab layers")? {
        for b in layer["blocks"].as_array().ok_or("Missing layer blocks")? {
            let id = field(b, "block_id")?;
            if id != caller {
                blocks.insert(id);
            }
        }
    }
    let expected = reviewed
        .as_object()
        .ok_or("Missing reviewed panes")?
        .keys()
        .map(String::as_str)
        .collect();
    if blocks != expected || identities(&session_panes(sid, &caller, Some(wid))?, wid)? != *reviewed
    {
        return Err("Panes or Codex activity changed. Review the tab again.".into());
    }
    Ok(())
}

pub struct Review {
    pub project: V,
    pub task: V,
    pub sid: String,
    pub wid: String,
    pub root: String,
    pub checkout: Checkout,
    pub label: String,
    pub last: bool,
    pub reviewed: V,
    pub closing: Vec<String>,
    pub staying: Vec<String>,
}

impl Review {
    pub fn owner(&self) -> &str {
        self.task["id"]
            .as_str()
            .or(self.project["id"].as_str())
            .unwrap_or("-")
    }
}

fn users(review: &mut Review, data: &V, sessions: &V) -> App<()> {
    let sessions = sessions.as_array().ok_or("Missing session information")?;
    let target = sessions
        .iter()
        .find(|s| s["session_id"] == review.sid)
        .ok_or("Task session changed")?;
    review.reviewed = identities(&target["panes"], &review.wid)?;
    let mut seen = HashSet::new();
    let mut labels = HashMap::new();
    for session in sessions {
        let sid = field(session, "session_id")?;
        let project = db::lookup(data, sid);
        for pane in list(&session["panes"]) {
            let window = field(pane, "window")?;
            let t = db::by_window(project, window);
            let here = sid == review.sid && window == review.wid;
            if !here
                && !under(string(&pane["cwd"]), &review.root)
                && !under(string(&t["root"]), &review.root)
            {
                continue;
            }
            seen.insert((sid, window));
            let detail = if yes(&pane["codex"]) {
                let name = ["label", "terminal", "id"]
                    .into_iter()
                    .find_map(|k| pane[k].as_str().filter(|s| !s.is_empty()))
                    .unwrap_or_default();
                format!("Codex   {name}  ·  {}", string(&pane["state"]))
            } else {
                "Terminal".into()
            };
            if here {
                review.closing.push(detail)
            } else {
                if !labels.contains_key(sid) {
                    labels.insert(sid, windows(sid)?);
                }
                let tab = labels[sid][window]["label"]
                    .as_str()
                    .filter(|l| !l.is_empty())
                    .or(t["name"].as_str())
                    .unwrap_or(window);
                review.staying.push(format!(
                    "{}  /  {tab}  ·  {detail}",
                    string(&session["label"])
                ))
            }
        }
    }
    for project in data.as_object().ok_or("Invalid registry")?.values() {
        for t in list(&project["tasks"]) {
            if yes(&t["finished"])
                || seen.contains(&(string(&project["sid"]), string(&t["window"])))
            {
                continue;
            }
            if under(string(&t["root"]), &review.root) {
                review.staying.push(format!(
                    "{}  /  {}  ·  registered task",
                    string(&project["name"]),
                    string(&t["name"])
                ))
            }
        }
    }
    Ok(())
}

pub fn inspect(sid: &str, wid: &str, current: bool) -> App<Review> {
    let data = db::data()?;
    let p = db::lookup(&data, sid);
    let task = db::by_window(p, wid);
    let (tabs, root, info, sessions) = std::thread::scope(|scope| -> App<_> {
        let tabs = scope.spawn(|| windows(sid));
        let sessions = scope.spawn(|| {
            let exclude = if current { block() } else { String::new() };
            rex_json(&[
                "do",
                &script("attention.lua"),
                &format!("exclude={exclude}"),
                "--json",
            ])
        });
        let root = if yes(task) {
            let path = field(task, "root")?;
            absolute(path).unwrap_or_else(|_| path.to_owned())
        } else if !yes(p) {
            let root = absolute(&git(".", &["rev-parse", "--show-toplevel"])?)?;
            if !managed(&root) {
                return Err("Not in a managed worktree".into());
            }
            root
        } else {
            String::new()
        };
        let info = checkout_info(&data, task, &root);
        Ok((tabs.join().unwrap()?, root, info, sessions.join().unwrap()?))
    })?;
    if tabs.get(wid).is_none() || p["overview"] == wid {
        return Err("Choose a live task tab".into());
    }
    let label = tabs[wid]["label"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(task["name"].as_str())
        .unwrap_or(wid);
    let mut review = Review {
        project: p.clone(),
        task: task.clone(),
        sid: sid.to_owned(),
        wid: wid.to_owned(),
        root,
        checkout: info,
        label: label.to_owned(),
        last: tabs.as_object().unwrap().len() == 1,
        reviewed: V::Null,
        closing: vec![],
        staying: vec![],
    };
    users(&mut review, &data, &sessions)?;
    let check = &mut review.checkout;
    if current && yes(task) && !std::env::current_dir()?.starts_with(&review.root) {
        check.keep = "the active pane is outside the task checkout".into()
    }
    if !review.staying.is_empty() {
        check.keep = "shared with another tab or task".into()
    }
    if !check.warning.is_empty() {
        check.keep = check.warning.clone()
    }
    if review
        .reviewed
        .as_object()
        .is_some_and(|r| r.values().any(|a| yes(&a["busy"])))
    {
        check.warning = if check.warning.is_empty() {
            "Interrupt Codex".into()
        } else {
            format!("Interrupt Codex · {}", check.warning)
        }
    }
    Ok(review)
}
