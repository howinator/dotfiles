//! PR hooks, tab shortcuts, the fzf picker and background dashboard refresh.
use super::*;
use pr_cache::{self as cache, Plan};
use regex::Regex;
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;
use support::*;
use terminal::{clean, fzf};

pub fn title(name: &str) -> &'static str {
    AgentStatus::from(name).presentation().title
}
// Use the same stowed table Lua reads at startup. Fall back as a unit
// during installation or when an outdated table lacks required entries.
const BUILTIN: &str = include_str!("../../.config/rex/status-icons.txt");
static ICON_TABLE: LazyLock<String> = LazyLock::new(|| {
    let path = home().join(".config/rex/status-icons.txt");
    std::fs::read_to_string(path)
        .ok()
        .filter(|s| valid_icons(s))
        .unwrap_or_else(|| BUILTIN.to_owned())
});
fn valid_icons(text: &str) -> bool {
    let mut keys = std::collections::HashSet::new();
    for row in text.lines() {
        let mut words = row.split_whitespace();
        let (Some(key), Some(glyph)) = (words.next(), words.next()) else {
            return false;
        };
        if !keys.insert(key) || glyph.contains(char::is_control) {
            return false;
        }
    }
    BUILTIN
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .chain(text.lines().flat_map(|l| l.split_whitespace().skip(2)))
        .all(|key| keys.contains(key))
}
#[test]
fn shared_icons_are_complete() {
    assert!(valid_icons(BUILTIN));
    assert!(!valid_icons(&BUILTIN.replace("ready 🟢", "")));
    assert!(!valid_icons(&format!("{BUILTIN}other ? missing")));
}
pub static ICONS: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
    ICON_TABLE
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            Some((words.next()?, words.next()?))
        })
        .collect()
});
pub static PREFIXES: LazyLock<V> = LazyLock::new(|| {
    let mut allowed = json!({"":true});
    for row in ICON_TABLE.lines() {
        let mut words = row.split_whitespace();
        let (Some(key), Some(glyph)) = (words.next(), words.next()) else {
            continue;
        };
        if !matches!(key, "closed" | "hidden") && !key.starts_with("tui_") {
            allowed[format!("{glyph} ")] = json!(true)
        }
        for other in words {
            allowed[format!("{glyph} {} ", ICONS[other])] = json!(true)
        }
    }
    allowed
});
pub fn icon(pr: &V, stale: bool) -> &'static str {
    pulls::status(pr, stale).icon()
}
pub fn pr_color(pr: &V, stale: bool) -> u8 {
    status_color(pulls::status(pr, stale))
}
pub fn status_color(status: pulls::PrStatus) -> u8 {
    status.presentation().1
}
pub fn pr_state(pr: &V) -> &'static str {
    match string(&pr["state"]) {
        "OPEN" if yes(&pr["isDraft"]) => "Draft",
        "OPEN" => "Open",
        "MERGED" => "Merged",
        "CLOSED" => "Closed",
        _ => "?",
    }
}
pub fn check_details(pr: &V) -> [String; 2] {
    let prior = &pr["rexPriorAlerts"];
    let field = |key: &str, historical: bool| {
        if historical {
            let detail = string(&prior[key]);
            if detail.is_empty() {
                return String::new();
            }
            format!("Last known {detail}")
        } else {
            string(&pr[key]).to_owned()
        }
    };
    [
        field(
            "ci",
            pr["checksState"] != "FAILED" && prior["checksState"] == "FAILED",
        ),
        field(
            "review",
            !pulls::changes_requested(pr)
                && (pulls::changes_requested(prior)
                    || (!pulls::review_requested(pr) && pulls::review_requested(prior))),
        ),
    ]
}

pub fn checks(pr: &V) -> String {
    check_details(pr)
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("  ")
}

pub fn elapsed(stamp: f64) -> String {
    if stamp == 0. {
        return String::new();
    }
    let age = (now() - stamp).max(0.) as u64;
    for (unit, n) in [("d", 86400), ("h", 3600), ("m", 60), ("s", 1)] {
        if age >= n || n == 1 {
            return format!("{}{unit}", age / n);
        }
    }
    String::new()
}
pub fn selected(panes: &V) -> &V {
    list(panes)
        .iter()
        .find(|p| yes(&p["selected"]))
        .unwrap_or(&V::Null)
}
pub fn stamp(pane: &V) -> f64 {
    timestamp(string(&pane["updated_at"])).unwrap_or_default()
}
pub fn label(raw: &str) -> String {
    static BADGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"  ⟦.*?⟧\z").unwrap());
    BADGE.replace(&clean(raw), "").into_owned()
}
// A checkout's fetch URL says nothing about pushurl, pushDefault or the
// destination chosen by gh. Only use evidence from the completed command.
fn push_destination<'a>(out: &'a str, branch: &str, sha: &str) -> Option<&'a str> {
    static DEST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^To (?:https://github\.com/|ssh://git@github\.com/|git@github\.com:)([\w.-]+/[\w.-]+?)(?:\.git)?/?$").unwrap()
    });
    static UPDATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*\+?\s*[0-9a-f]{7,40}\.{2,3}([0-9a-f]{7,40})\s+(\S+) -> (\S+)(?: \(forced update\))?$").unwrap()
    });
    let mut destinations = out.lines().filter(|line| line.starts_with("To "));
    let dest = destinations.next()?;
    if destinations.next().is_some() {
        return None;
    }
    let repo = DEST.captures(dest)?.get(1)?.as_str();
    let mut refs = out
        .lines()
        .skip_while(|line| *line != dest)
        .filter(|line| line.contains(" -> "));
    let update = UPDATE.captures(refs.next()?)?;
    (refs.next().is_none()
        && sha.starts_with(&update[1])
        && (&update[2] == branch || &update[2] == "HEAD")
        && &update[3] == branch)
        .then_some(repo)
}

fn gh_destination(op: &str, target: &str, repo: Option<&str>, out: &str) -> Option<String> {
    static CONFIRM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^✓ (Closed|Reopened|Merged|Squashed and merged|Rebased and merged) pull request ([\w.-]+/[\w.-]+)#([0-9]+)(?:\s|$)").unwrap()
    });
    // The hook and the shell can have different environments. Neither
    // GH_REPO nor a hostless receipt distinguishes GHES from github.com.
    if std::env::var("GH_HOST").is_ok_and(|host| !host.eq_ignore_ascii_case("github.com")) {
        return None;
    }
    let explicit = graphql::PR_URL.captures(target);
    let repo = match repo {
        Some(name) => Some(name.strip_prefix("github.com/")?),
        None if explicit.is_some() => None,
        None => return None,
    };
    let number = explicit
        .as_ref()
        .map_or(target, |m| &m[2])
        .parse::<u64>()
        .ok()?;
    let mut selected = explicit.as_ref().map(|m| &m[1]);
    let mut confirmations = out.lines().filter_map(|line| CONFIRM.captures(line));
    let confirmation = confirmations.next();
    if confirmations.next().is_some() || (op == "merge" && confirmation.is_none()) {
        return None;
    }
    if let Some(m) = &confirmation {
        let confirmed = match &m[1] {
            "Closed" => "close",
            "Reopened" => "reopen",
            "Merged" | "Squashed and merged" | "Rebased and merged" => "merge",
            _ => return None,
        };
        if confirmed != op || m[3].parse::<u64>().ok()? != number {
            return None;
        }
    }
    for name in [repo, confirmation.as_ref().map(|m| &m[2])]
        .into_iter()
        .flatten()
    {
        if selected.is_some_and(|old| !old.eq_ignore_ascii_case(name)) {
            return None;
        }
        selected = Some(name);
    }
    let url = format!("https://github.com/{}/pull/{number}", selected?);
    graphql::PR_URL.is_match(&url).then_some(url)
}

fn confirmed_action(event: &V, command: &str, out: &str) -> App<bool> {
    use observations::Action;
    let receipt = event["tool_use_id"].as_str();
    let response = &event["tool_response"];
    let exit = response
        .get("exit_code")
        .or_else(|| response.get("exitCode"))
        .or_else(|| event.get("exit_code"));
    if exit != Some(&json!(0))
        || yes(&response["interrupted"])
        || yes(&response["is_error"])
        || command.contains([';', '|', '&', '\n', '`', '$', '>', '<', '(', ')'])
    {
        return Ok(false);
    }
    let Ok(words) = shell_words::split(command) else {
        return Ok(false);
    };
    let mut args = words.iter().map(String::as_str).collect::<Vec<_>>();
    let mut repo = None;
    if let ["gh", "-R" | "--repo", name, ..] = args.as_slice() {
        repo = Some(name.to_string());
        args.drain(1..3);
    }
    let cwd = event["cwd"].as_str().unwrap_or(".");
    let (url, action) = match args.as_slice() {
        ["gh", "pr", "create", rest @ ..]
            if !rest
                .iter()
                .any(|s| matches!(*s, "--dry-run" | "--web" | "-w"))
                && graphql::PR_URL.is_match(out.trim()) =>
        {
            (out.trim().to_owned(), Action::Create)
        }
        ["gh", "pr", op @ ("close" | "reopen" | "merge"), target, rest @ ..]
            if rest.iter().all(|s| {
                matches!(
                    *s,
                    "--delete-branch"
                        | "-d"
                        | "--squash"
                        | "-s"
                        | "--merge"
                        | "-m"
                        | "--rebase"
                        | "-r"
                )
            }) =>
        {
            let Some(url) = gh_destination(op, target, repo.as_deref(), out) else {
                return Ok(false);
            };
            let action = match *op {
                "close" => Action::Close,
                "reopen" => Action::Reopen,
                "merge" => Action::Merge,
                _ => return Ok(false),
            };
            (url, action)
        }
        ["git", "push", rest @ ..]
            if rest.iter().all(|a| {
                matches!(
                    *a,
                    "origin" | "HEAD" | "-u" | "--set-upstream" | "--force-with-lease"
                )
            }) =>
        {
            let branch = git(cwd, &["branch", "--show-current"])?;
            let sha = git(cwd, &["rev-parse", "HEAD"])?;
            if branch.is_empty() || !reviews::github::oid(&sha) {
                return Ok(false);
            }
            let Some(repo) = push_destination(out, &branch, &sha) else {
                return Ok(false);
            };
            let prefix = format!("https://github.com/{}/pull/", repo.to_ascii_lowercase());
            let here = identity()?;
            let data = registry::data()?;
            let sid = field(&here, "session_id")?;
            let task =
                registry::by_window(registry::lookup(&data, sid), field(&here, "window_id")?);
            let key = if task.is_null() {
                sid.to_owned()
            } else {
                registry::cache_id(task)?
            };
            let data = cache::snapshot(&key)?;
            let urls = list(&data["prs"])
                .iter()
                .filter(|p| {
                    p["state"] == "OPEN"
                        && p["headRefName"] == branch
                        && p["isCrossRepository"] == false
                        && string(&p["url"]).to_lowercase().starts_with(&prefix)
                })
                .map(|p| string(&p["url"]))
                .collect::<Vec<_>>();
            cache::local(&urls, Some(Action::Push(sha)), receipt)?;
            return Ok(true);
        }
        _ => return Ok(false),
    };
    cache::local(&[&url], Some(action), receipt)?;
    Ok(true)
}

fn post_tool() -> App<()> {
    if block().is_empty() {
        return Ok(());
    }
    let event = stdin_json()?;
    let create = Regex::new(r"\bgh\s+(?:(?:-R|--repo)\s+\S+\s+)?pr\s+create\b")?;
    let command = string(&event["tool_input"]["command"]);
    let submit = Regex::new(r"\bgt\s+(?:submit|ss|s)\b")?.is_match(command);

    let response = &event["tool_response"];
    let out = if response.is_object() {
        response
            .get("stdout")
            .filter(|v| yes(v))
            .unwrap_or(&response["output"])
    } else {
        response
    };
    let combined = format!("{}\n{}", string(out), string(&response["stderr"]));
    if confirmed_action(
        &event,
        command,
        if create.is_match(command) {
            string(out)
        } else {
            &combined
        },
    )? || !submit && !create.is_match(command)
    {
        return Ok(());
    }
    if response
        .get("exit_code")
        .or_else(|| response.get("exitCode"))
        .or_else(|| event.get("exit_code"))
        .is_some_and(|code| code != 0)
        || yes(&response["interrupted"])
        || yes(&response["is_error"])
    {
        return Ok(());
    }
    if submit {
        let pattern = Regex::new(
            r"https://(?:app\.graphite\.(?:com|dev)/github/pr/([\w.-]+/[\w.-]+)/|github\.com/([\w.-]+/[\w.-]+)/pull/)([0-9]+)\b",
        )?;
        let mut urls = vec![];
        for m in pattern.captures_iter(string(out)) {
            let repo = m.get(1).or_else(|| m.get(2)).unwrap().as_str();
            let url = format!("https://github.com/{repo}/pull/{}", &m[3]);
            if repo_settings::Settings::pr(&url)?.graphite() {
                urls.push(url);
            }
        }
        return cache::track(&urls.iter().map(String::as_str).collect::<Vec<_>>());
    }
    cache::track(
        &string(out)
            .lines()
            .map(str::trim)
            .filter(|s| graphql::PR_URL.is_match(s))
            .collect::<Vec<_>>(),
    )
}

pub fn browse(url: &str) -> App<()> {
    if !graphql::PR_URL.is_match(url) {
        return Err("Invalid GitHub pull request URL".into());
    }
    checked(
        Command::new("gh").args(["pr", "view", url, "--web"]),
        None,
        20,
    )?;
    Ok(())
}
pub fn pr_name(pr: &V) -> String {
    let repo = graphql::PR_URL
        .captures(string(&pr["url"]))
        .map(|m| m[1].to_owned())
        .unwrap_or_default();
    format!("{repo}#{}", pulls::number(pr))
}

fn pick(mut data: V, project_scope: bool, preferred: Option<(&V, &str)>) -> App<()> {
    let stale = yes(&data["stale"]);
    // Project snapshots already propagate each owner's staleness to its PRs.
    let missing = stale && !project_scope;
    priority::sort_pulls(array_mut(&mut data["prs"])?, missing);
    if let Some((project, id)) = preferred {
        cache::prioritize_open(&mut data, project, id);
    }
    repo_settings::ordering()(array_mut(&mut data["prs"])?);
    let prs = list(&data["prs"]);
    if prs.is_empty() {
        return Err("No cached PRs. Refresh checks and try again.".into());
    }
    let mut lines = vec![];
    for pr in prs {
        let owners = list(&pr["owners"])
            .iter()
            .map(string)
            .collect::<Vec<_>>()
            .join(", ");
        let mut title = string(&pr["title"]).to_owned();
        if let Some(parent) = pr["stackParent"].as_str() {
            title = format!("{parent}  {title}");
        }
        if !owners.is_empty() {
            title.push_str(&format!(" · {owners}"))
        }
        lines.push(clean(&format!(
            "{}{:7} {}  {}  {}  {title}",
            pulls::status(pr, missing).review_prefix(),
            pr_state(pr),
            pr_name(pr),
            priority::pull(pr, missing).hint,
            checks(pr)
        )))
    }
    let prompt = if stale {
        "Stale · Open PR › "
    } else {
        "Open PR › "
    };
    let choice = fzf(
        usage::Action::PickPr,
        Command::new("fzf").args(["--layout=reverse", "--prompt", prompt, "--no-sort"]),
        &lines,
    )?;
    let index = lines
        .iter()
        .position(|l| l == &choice)
        .ok_or("Invalid selection")?;
    browse(field(&prs[index], "url")?)
}
pub(super) fn project_picker(p: &V, rows: &[V]) -> App<V> {
    let mut data = cache::project(p)?;
    let prs = array_mut(&mut data["prs"])?;
    let visibility = tags::Visibility::load()?;
    let parent_hidden = visibility.is_hidden(&tags::session(field(p, "sid")?)?);
    visibility.mark_owners(prs, p, parent_hidden);
    priority::mark_fixes(prs, p, rows);
    Ok(data)
}

pub fn open(id: &str, p: &V, rows: &[V]) -> App<()> {
    let data = if yes(p) {
        project_picker(p, rows)?
    } else {
        let data = cache::snapshot(id)?;
        if let Some(task) = id.strip_prefix("task:") {
            let registry = registry::data()?;
            let project = registry
                .as_object()
                .into_iter()
                .flat_map(|m| m.values())
                .find(|p| list(&p["tasks"]).iter().any(|t| t["id"] == task));
            let project = project.unwrap_or(&V::Null);
            let mut snapshot = cache::with_reviews(data, project);
            priority::mark_fixes(array_mut(&mut snapshot["prs"])?, project, rows);
            snapshot
        } else {
            data
        }
    };
    pick(data, yes(p), None)
}

struct Row {
    sid: String,
    label: String,
    pane: V,
    plan: Plan,
}
impl Row {
    fn format(&self, summary: &str, snapshot: &V) -> (priority::Next, &str, String) {
        let state = string(&self.pane["state"]);
        let AgentStyle {
            title, ansi: color, ..
        } = AgentStatus::from(state).presentation();
        let updated = stamp(&self.pane);
        let id = self.pane["id"].as_str().unwrap_or("-");
        (
            priority::work(Some(AgentStatus::from(state)), updated, snapshot),
            &self.plan.id,
            format!(
                "{}\t{id}\t\x1b[38;5;{color}m● {title:11}\x1b[0m {:>5}   {summary:<16}  {}",
                self.sid,
                elapsed(updated),
                self.label
            ),
        )
    }
}

fn inspect(session: &V) -> App<Row> {
    let sid = field(session, "session_id")?;
    let panes = panes(sid, &block()).unwrap_or_default();
    let pane = selected(&panes);
    let mut label = label(string(&session["label"]));
    let cwd = string(&pane["cwd"]);
    let branch = if cwd.is_empty() {
        None
    } else {
        git(cwd, &["branch", "--show-current"]).ok()
    };
    if branch.as_deref().is_some_and(|s| !s.is_empty())
        && !label.ends_with("· 🚀")
        && !label.contains('/')
        && Path::new(cwd).starts_with(home().join(".worktrees"))
    {
        if let Ok(common) = git(
            cwd,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        ) {
            if let Some(repo) = Path::new(&common)
                .parent()
                .and_then(Path::file_name)
                .and_then(|s| s.to_str())
            {
                let prefix = label
                    .split_once(" · ")
                    .filter(|(n, _)| n.bytes().all(|b| b.is_ascii_digit()))
                    .map(|(n, _)| n.len() + " · ".len())
                    .unwrap_or(0);
                label.insert_str(prefix, &format!("{repo}/"));
            }
        }
    }
    Ok(Row {
        sid: sid.into(),
        label,
        pane: pane.clone(),
        plan: Plan::new(sid, cwd, branch.as_deref()),
    })
}

fn project_rows(p: &V, open_only: bool) -> App<Vec<Row>> {
    let mut out = vec![];
    for t in list(&p["tasks"]) {
        let key = registry::cache_id(t)?;
        let name = field(t, "name")?;
        let dir = string(&t["root"]);
        let (plan, label) = if yes(&t["finished"]) {
            if !cache::needs_refresh(&key)? {
                continue;
            }
            (Plan::new(&key, "", Some("")), name.to_owned())
        } else {
            if dir.is_empty() || (open_only && !cache::needs_refresh(&key)?) {
                continue;
            }
            let branch = git(dir, &["branch", "--show-current"])
                .ok()
                .filter(|s| !s.is_empty());
            (
                Plan::new(&key, dir, branch.as_deref()),
                format!("{}/{name}", string(&p["name"])),
            )
        };
        out.push(Row {
            sid: field(p, "sid")?.into(),
            label,
            pane: V::Null,
            plan,
        });
    }
    Ok(out)
}

pub(crate) fn refresh_project(p: &V) -> App<()> {
    let plans = project_rows(p, false)?
        .into_iter()
        .map(|row| row.plan)
        .collect::<Vec<_>>();
    if !plans.is_empty() {
        cache::refresh(&plans, false)?;
    }
    Ok(())
}

fn tab_prs(latest: bool) -> App<()> {
    let here = identity()?;
    let (sid, wid) = (field(&here, "session_id")?, field(&here, "window_id")?);
    let data = registry::data()?;
    let p = registry::lookup(&data, sid);
    let t = registry::by_window(p, wid);
    let project_scope = !latest && yes(p);
    // Keep the line-oriented picker for callers without an interactive terminal.
    if project_scope && terminal::interactive() {
        return board::shortcut(p, t["id"].as_str());
    }
    if !project_scope {
        println!("Checking open PRs…");
    }
    let snapshot = if project_scope {
        project_picker(p, &[])?
    } else if p["overview"] == wid {
        refresh_project(p)?;
        cache::project(p)?
    } else {
        if yes(p) && (!yes(&t["root"]) || yes(&t["finished"])) {
            return Err("Switch to a project task or Overview to view PRs.".into());
        }
        let key = if t.is_null() {
            cache::tab_id(&here)?
        } else {
            registry::cache_id(t)?
        };
        let dir = t["root"].as_str().unwrap_or(".");
        let branch = git(dir, &["branch", "--show-current"]).ok();
        cache::refresh(&[Plan::new(&key, dir, branch.as_deref())], false)?;
        cache::with_reviews(cache::snapshot(&key)?, p)
    };
    let prs: Vec<_> = list(&snapshot["prs"])
        .iter()
        .filter(|pr| pr["state"] == "OPEN")
        .cloned()
        .collect();
    let stale = yes(&snapshot["stale"]);
    if prs.is_empty() {
        return Err(if stale {
            "Could not verify open PRs."
        } else {
            "No open PRs here."
        }
        .into());
    }
    if latest && !stale {
        browse(field(&prs[0], "url")?)
    } else {
        pick(
            json!({"prs":prs,"stale":stale}),
            project_scope || p["overview"] == wid,
            t["id"].as_str().map(|id| (p, id)),
        )
    }
}

fn rows(args: &Args) -> App<()> {
    let data = registry::data()?;
    let sessions = rex_json(&["ls", "--json"])?;
    let mut groups = vec![];
    let open = args.has("--open-only");
    for session in list(&sessions["sessions"]) {
        let sid = field(session, "session_id")?;
        if args.get("--project-session").is_some_and(|s| s != sid) {
            continue;
        }
        let p = registry::lookup(&data, sid);
        if yes(p) || !open || cache::needs_refresh(sid)? {
            groups.push((session, p))
        }
    }
    let mut rows = vec![];
    for chunk in groups.chunks(8) {
        std::thread::scope(|scope| -> App<()> {
            let handles: Vec<_> = chunk
                .iter()
                .map(|(session, p)| {
                    scope.spawn(move || {
                        if yes(p) {
                            project_rows(p, open)
                        } else {
                            inspect(session).map(|r| vec![r])
                        }
                    })
                })
                .collect();
            for job in handles {
                rows.extend(job.join().map_err(|_| "Cannot inspect session")??)
            }
            Ok(())
        })?
    }
    let plans = rows.iter().map(|row| row.plan.clone()).collect::<Vec<_>>();
    let summaries = cache::refresh(&plans, args.has("--refresh"))?;
    for (_, p) in groups {
        if yes(p) {
            if args.has("--refresh") {
                // Multiple tasks can share a PR. Replay each original event
                // once, in batch and alias order, regardless of task order.
                let fresh = rows
                    .iter()
                    .zip(&summaries)
                    .filter(|(row, _)| row.sid == string(&p["sid"]))
                    .flat_map(|(_, summary)| summary.observed.iter().cloned())
                    .collect::<std::collections::BTreeMap<_, _>>();
                reviews::incidents::refresh(p, fresh.into_values())?;
            }
            cache::badges(field(p, "sid")?)
        }
    }
    let mut formatted: Vec<_> = rows
        .iter()
        .zip(summaries)
        .map(|(row, refreshed)| {
            let mut result = refreshed.result;
            let p = registry::lookup(&data, &row.sid);
            let snapshot = cache::with_reviews(result["snapshot"].take(), p);
            let prefix =
                pulls::aggregate(list(&snapshot["prs"]), yes(&snapshot["stale"])).review_prefix();
            row.format(
                &format!("{prefix}{}", string(&result["summary"])),
                &snapshot,
            )
        })
        .collect();
    formatted.sort_by_key(|(next, id, _)| (next.key(), *id));
    for (_, _, line) in formatted {
        println!("{line}")
    }
    Ok(())
}

pub fn run(argv: &[String]) -> App<()> {
    let args = Args::parse(
        argv,
        &[
            "--post-tool",
            "--latest-pr",
            "--tab-prs",
            "--track",
            "--rows",
            "--open-only",
            "--refresh",
        ],
        &["--open", "--project-session"],
    )?;
    let (surface, key) = [
        "--post-tool",
        "--latest-pr",
        "--tab-prs",
        "--open",
        "--track",
        "--rows",
    ]
    .into_iter()
    .find(|k| args.has(k) || args.get(k).is_some())
    .map(|key| {
        (
            if matches!(key, "--post-tool" | "--rows") {
                usage::Surface::Internal
            } else {
                usage::Surface::Cli
            },
            key,
        )
    })
    .unwrap_or((usage::Surface::Cli, "dashboard"));
    usage::command(surface, key, || {
        if args.has("--post-tool") {
            post_tool()
        } else if args.has("--latest-pr") || args.has("--tab-prs") {
            if let Err(e) = tab_prs(args.has("--latest-pr")) {
                if e.to_string() != terminal::CANCELLED {
                    terminal::dismiss(&e.to_string())?;
                }
                return Err(terminal::CANCELLED.into());
            }
            Ok(())
        } else if let Some(id) = args.get("--open") {
            open(id, &V::Null, &[])
        } else if args.has("--track") {
            cache::track(&args.words)
        } else if args.has("--rows") {
            rows(&args)
        } else {
            home::run(&["--attention".into()])
        }
    })
}
