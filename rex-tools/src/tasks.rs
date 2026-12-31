//! Plans are separate from launches. Save verified worktrees before attempting
//! to start a tab so a failed launch can be resumed without overwriting work.
use super::*;
use registry as db;
use std::path::Path;
use std::process::Command;
use support::*;
use terminal::ask;

pub fn slug(text: &str) -> String {
    let s = text
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if s.is_empty() {
        "task".to_owned()
    } else {
        s.chars().take(40).collect()
    }
}

pub fn auto_name(p: &V, text: &str) -> String {
    let slug = slug(text);
    let base = slug.trim_end_matches('-');
    let mut name = base.to_owned();
    let mut i = 1;
    while db::task(p, &name).is_ok() {
        i += 1;
        name = format!("{base}-{i}")
    }
    name
}

fn configured_base(settings: &repo_settings::Settings) -> Option<String> {
    (settings.trunk.is_some() || settings.graphite())
        .then(|| format!("origin/{}", settings.trunk()))
}

pub fn default_base(repo: &str) -> App<String> {
    if let Some(base) = configured_base(&repo_settings::Settings::checkout(repo)?) {
        git(
            repo,
            &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
        )
        .map_err(|_| format!("Fetch configured base {base} first."))?;
        return Ok(base);
    }
    local_base(repo)
}

fn local_base(repo: &str) -> App<String> {
    for reference in ["origin/main", "origin/HEAD", "HEAD"] {
        if git(
            repo,
            &["rev-parse", "--verify", &format!("{reference}^{{commit}}")],
        )
        .is_ok()
        {
            return Ok(reference.to_owned());
        }
    }
    Err("No commits in repository".into())
}

pub struct Plan<'a> {
    pub name: Option<&'a str>,
    pub prompt: &'a str,
    pub repo: &'a str,
    pub base: Option<&'a str>,
    pub deps: &'a [&'a str],
    pub lead: bool,
    pub context: bool,
}
impl Plan<'_> {
    pub fn save(&self, pid: &str) -> App<String> {
        let repo = primary(&absolute(self.repo)?)?;
        db::edit(|data| {
            let p = db::current(data, pid)?;
            let base = match self.base {
                Some(s) if s.starts_with('@') => {
                    let parent = db::task(p, &s[1..])?;
                    if parent["repo"] != repo {
                        return Err("Stacked tasks must share a repository".into());
                    }
                    field(parent, "branch")?.to_owned()
                }
                Some(s) if !s.is_empty() => s.to_owned(),
                _ => default_base(&repo)?,
            };
            let name = self
                .name
                .map(str::to_owned)
                .unwrap_or_else(|| auto_name(p, if self.lead { "lead" } else { self.prompt }));
            let index = db::propose(p, &name, self.prompt, &repo, &base, self.deps, self.lead)?;
            let t = &mut p["tasks"][index];
            t["context"] = json!(if self.context { "project" } else { "none" });
            Ok(field(t, "id")?.to_owned())
        })
    }
}

pub fn revise(pid: &str, name: &str, text: &str, base: &str) -> App<()> {
    db::edit(|data| {
        let p = db::current(data, pid)?;
        let i = db::index(p, name)?;
        let t = &p["tasks"][i];
        db::unclaimed(p, t)?;
        if yes(&t["root"]) || yes(&t["finished"]) || text.trim().is_empty() {
            return Err("Supply a prompt for a planned task".into());
        }
        if !base.is_empty() {
            for other in list(&p["tasks"]) {
                if other["repo"] == t["repo"] && other["branch"] == base {
                    db::unclaimed(p, other)?
                }
            }
            p["tasks"][i]["base"] = json!(base)
        }
        p["tasks"][i]["prompt"] = json!(text);
        let msg = format!("Revised {}", string(&p["tasks"][i]["name"]));
        db::task_event(p, i, &msg)
    })
}

pub fn editor(p: &V) -> App<()> {
    let command = std::env::var("EDITOR")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "nvim".into());
    let parts = shell_words::split(&command)?;
    let (exe, args) = parts.split_first().ok_or("No editor")?;
    if !Command::new(exe)
        .args(args)
        .arg(db::dir(p)?.join("brief.md"))
        .status()?
        .success()
    {
        return Err("Editor failed".into());
    }
    Ok(())
}

const LAUNCH: &str = r#"prompt=$(rex-project prompt) || exit 1
rex split -s "$REX_BLOCK" -b "$REX_BLOCK" --split=below --ratio 30 --focus=false -c "$PWD" >/dev/null || exit 1
codex -c "shell_environment_policy.set.REX_BLOCK=\"$REX_BLOCK\"" -- "$prompt""#;

// Only new Rex branches can be enrolled. Keep the worktree and pending
// parent across a failed CLI call so retry never recreates the branch.
fn track(task: &V) -> App<()> {
    let root = field(task, "root")?;
    let branch = field(task, "branch")?;
    let parent = field(task, "graphite_parent")?;
    let gt = |args: &[&str]| checked(Command::new("gt").current_dir(root).args(args), None, 20);
    if git(root, &["branch", "--show-current"])? != branch {
        return Err("Graphite checkout changed".into());
    }
    if let Ok(actual) = gt(&["parent", "--no-interactive"]) {
        if actual != parent {
            return Err("Existing Graphite parent differs. Check gt log.".into());
        }
        return Ok(());
    }
    if git(root, &["rev-parse", "HEAD"])?
        != git(
            root,
            &["rev-parse", "--verify", &format!("refs/heads/{parent}")],
        )?
    {
        return Err(
            format!("Sync local parent {parent} with the task base before tracking.").into(),
        );
    }
    gt(&["track", branch, "--parent", parent, "--no-interactive"]).map_err(|_| {
        format!("Cannot track {branch} on {parent}. Check gt init and gt log, then retry.")
    })?;
    Ok(())
}

pub fn launch(
    pid: &str,
    name: &str,
    focus: bool,
    source_window: &str,
    client: Option<&str>,
    mode: dependencies::Start,
) -> App<()> {
    let (saved, approved) = db::edit(|data| {
        let p = db::current(data, pid)?;
        let i = db::index(p, name)?;
        let t = &p["tasks"][i];
        db::unclaimed(p, t)?;
        let live = windows(field(p, "sid")?)?
            .get(string(&t["window"]))
            .is_some();
        session_rows::TaskState::resolve(list(&p["tasks"]), t, live, || None)?.ensure_inactive()?;
        let approved = mode.check(list(&p["tasks"]), t)?;
        let settings = repo_settings::Settings::checkout(field(t, "repo")?)?;
        let parent = if !yes(&t["root"]) && settings.graphite() {
            let base = field(t, "base")?;
            let parent = base.strip_prefix("origin/").unwrap_or(base);
            git(field(t, "repo")?, &["check-ref-format", "--branch", parent])?;
            let tip = git(
                field(t, "repo")?,
                &["rev-parse", "--verify", &format!("refs/heads/{parent}")],
            )
            .map_err(|_| "Graphite requires a local parent branch. Sync or select a task base.")?;
            if tip
                != git(
                    field(t, "repo")?,
                    &["rev-parse", "--verify", "--end-of-options", base],
                )?
            {
                return Err(
                    format!("Sync local parent {parent} with {base} before starting.").into(),
                );
            }
            Some(parent.to_owned())
        } else {
            None
        };
        let root = worktree::checkout(
            Path::new(field(t, "repo")?),
            field(t, "branch")?,
            field(t, "base")?,
            string(&t["root"]),
        )?;
        if !yes(&t["root"]) {
            let message = format!("Created worktree {}", field(t, "name")?);
            p["tasks"][i]["root"] = json!(root);
            if let Some(parent) = parent {
                p["tasks"][i]["graphite_parent"] = json!(parent);
            }
            db::task_event(p, i, &message)?;
        }
        Ok((p["tasks"][i].clone(), approved))
    })?;
    let (sid, wid) = db::edit(|data| {
        let p = db::current(data, pid)?;
        let i = db::index(p, name)?;
        let sid = field(p, "sid")?.to_owned();
        let t = &p["tasks"][i];
        db::unclaimed(p, t)?;
        if ["id", "root", "branch", "repo", "base"]
            .iter()
            .any(|k| t[*k] != saved[*k])
            || yes(&t["finished"])
            || windows(&sid)?.get(string(&t["window"])).is_some()
        {
            return Err("Task no longer available".into());
        }
        let bypass = mode.check(list(&p["tasks"]), t)?;
        if bypass.is_some() && bypass != approved {
            return Err("Blockers changed during launch".into());
        }
        if yes(&t["graphite_parent"])
            && repo_settings::Settings::checkout(field(t, "repo")?)?.graphite()
        {
            track(t)?;
        }
        let mut source = db::by_window(p, source_window);
        if source.is_null() || source["id"] == t["id"] {
            source = db::owner(p)
        }
        let from = (yes(source) && source["id"] != t["id"]).then(|| source["id"].clone());
        let name = field(t, "name")?.to_owned();
        let result = rex_json(&[
            "window",
            "new",
            "-s",
            &sid,
            &name,
            "--json",
            "--focus=false",
            "-c",
            field(t, "root")?,
            "--shell=none",
            "--",
            "/bin/zsh",
            "-lic",
            LAUNCH,
        ])?;
        let wid = field(&result, "window_id")?.to_owned();
        let t = &mut p["tasks"][i];
        if let Some(from) = from {
            t["source"] = from
        }
        remove(t, "graphite_parent");
        db::touch(t);
        remove(t, "tab");
        t["window"] = json!(wid);
        t["main_agent"] = json!({"launching":true});
        remove(t, "dependency_override");
        let mut message = format!("Launched {name}");
        if let Some(reason) = bypass {
            t["dependency_override"] = json!(reason);
            message.push_str(&format!(" · {reason}"));
        }
        db::record(p, &message)?;
        Ok((sid, wid))
    })?;
    if focus {
        navigation::select_window(&sid, &wid, client)?
    }
    Ok(())
}

pub type Options = (String, String, Vec<String>);

/// Each read supplies a completion callback. Rejected input drops it without
/// accepting the field, even when the next attempt succeeds.
pub fn advanced<F: FnOnce() -> App<()>>(
    p: &V,
    planned: bool,
    mut read: impl FnMut(&str, &[String], &str, &str) -> App<(String, F)>,
) -> App<Options> {
    let mut error = "";
    let (repo, local) = loop {
        let repo = field(p, "repo")?;
        let (path, accept) = read(&format!("1/3  Repository [{repo}]"), &[], error, "")?;
        let path = if path.trim().is_empty() {
            repo
        } else {
            path.trim()
        };
        if let Ok(dir) = absolute(path).and_then(|s| primary(&s)) {
            if let Ok(reference) = local_base(&dir) {
                accept()?;
                break (dir, reference);
            }
        }
        error = "Choose a local Git checkout with at least one commit.";
    };
    let settings = repo_settings::Settings::checkout(&repo)?;
    let default = configured_base(&settings).unwrap_or(local);
    let tasks: Vec<_> = list(&p["tasks"])
        .iter()
        .filter(|t| !yes(&t["finished"]))
        .collect();
    let mut choices = Vec::new();
    for (index, task) in tasks.iter().enumerate() {
        let branch = if yes(&task["root"]) {
            string(&task["branch"])
        } else {
            "planned"
        };
        let extra = if task["repo"] != repo {
            " · other repo"
        } else {
            ""
        };
        choices.push(format!(
            "{}  {}  ·  {branch}{extra}",
            index + 1,
            string(&task["name"])
        ))
    }
    let number = |raw: &str| {
        raw.parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| tasks.get(i).copied())
    };
    let resolve = |raw: &str| {
        let s = raw.strip_prefix('@').unwrap_or(raw);
        number(s).or_else(|| {
            tasks
                .iter()
                .copied()
                .find(|t| t["id"] == s || t["name"] == s)
        })
    };
    error = "";
    let base = loop {
        let (value, accept) = read(
            &format!("2/3  Start from [{default}]"),
            &choices,
            error,
            "Start from a Git branch or commit. A task number uses that task's committed work.",
        )?;
        let value = if value.trim().is_empty() {
            &default
        } else {
            value.trim()
        };
        let task = if value.starts_with('@') {
            resolve(value)
        } else {
            number(value)
        };
        if value.starts_with('@') && task.is_none() {
            error = "Unknown task. Enter a number from the list or press Enter for the default.";
            continue;
        }
        if task.is_some_and(|t| t["repo"] != repo || !yes(&t["root"])) {
            error = "Choose a started task in this repository.";
            continue;
        }
        let base = task.map(|t| string(&t["branch"])).unwrap_or(value);
        if git(
            &repo,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{base}^{{commit}}"),
            ],
        )
        .is_ok()
        {
            accept()?;
            break base.to_owned();
        }
        error = "No local commit found for that ref. Fetch it or choose another base."
    };
    let policy = settings.label();
    let mut error = String::new();
    let action = if planned { "save plan" } else { "launch now" };
    'select: loop {
        let (value, accept) = read(
            &format!("3/3  Wait for task numbers or names [Enter to {action}]"),
            &choices,
            &error,
            &format!("{policy} · Using {base}. Wait for finish or use ready:NAME for early handoff. Waiting does not change the base."),
        )?;
        let mut deps = vec![];
        for token in value.replace(',', " ").split_whitespace() {
            let Some(t) = resolve(token.strip_prefix("ready:").unwrap_or(token)) else {
                error = format!("Unknown task {token:?}. Use numbers or names from the list.");
                continue 'select;
            };
            let mut id = field(t, "id")?.to_owned();
            if token.starts_with("ready:") {
                id.insert_str(0, "ready:")
            }
            if !deps.contains(&id) {
                deps.push(id)
            }
        }
        accept()?;
        return Ok((repo, base, deps));
    }
}

pub fn ask_task(
    p: &V,
    planned: bool,
    lead: bool,
    source: &str,
    mut more: bool,
    client: Option<&str>,
) -> App<String> {
    println!("Launch includes the saved project handoff and project notes.");
    let mut prompt = if lead {
        "Support project planning and follow your current role instructions.".into()
    } else {
        ask("Task (/advanced for options) › ")?.trim().to_owned()
    };
    if prompt == "/advanced" || prompt.starts_with("/advanced ") {
        more = true;
        prompt = prompt["/advanced".len()..].trim().to_owned();
        if prompt.is_empty() {
            prompt = ask("Task › ")?.trim().to_owned()
        }
    }
    if prompt.is_empty() {
        return Err(terminal::CANCELLED.into());
    }
    let options = if more {
        println!("\nAdvanced options   ·   Enter accepts each default   ·   Esc cancels");
        let mut listed = false;
        Some(advanced(p, planned, |label, choices, error, hint| {
            if !listed && !choices.is_empty() {
                println!("\nProject tasks\n  {}", choices.join("\n  "));
                listed = true;
            }
            println!("{}", if error.is_empty() { hint } else { error });
            Ok((ask(&format!("{label} › "))?, || Ok(())))
        })?)
    } else {
        None
    };
    let id = save_prompt(p, &prompt, lead, options)?;
    finish_prompt(p, &id, planned, source, client)
}

pub fn save_prompt(p: &V, prompt: &str, lead: bool, options: Option<Options>) -> App<String> {
    let (repo, base, deps) =
        options.unwrap_or((field(p, "repo")?.to_owned(), String::new(), vec![]));
    let deps = deps.iter().map(String::as_str).collect::<Vec<_>>();
    let pid = field(p, "id")?;
    Plan {
        name: None,
        prompt,
        repo: &repo,
        base: Some(&base),
        deps: &deps,
        lead,
        context: true,
    }
    .save(pid)
}

pub fn finish_prompt(
    p: &V,
    id: &str,
    planned: bool,
    source: &str,
    client: Option<&str>,
) -> App<String> {
    let pid = field(p, "id")?;
    let data = db::data()?;
    let current = &data[pid];
    let task = db::task(current, id)?;
    let name = field(task, "name")?;
    let waiting = project::blockers(list(&current["tasks"]), task);
    if planned || !waiting.is_empty() {
        if !planned {
            navigation::open_board(pid, client)?
        }
        let suffix = if waiting.is_empty() {
            String::new()
        } else {
            format!(" · waiting for {}", waiting.join(", "))
        };
        return Ok(format!("Saved {name}{suffix}"));
    }
    launch(pid, id, true, source, client, dependencies::Start::Normal)?;
    Ok(format!("Launched {name}"))
}
