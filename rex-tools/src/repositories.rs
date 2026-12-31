//! Resolve nested directories and linked worktrees to their primary checkout.
use super::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex};
use support::*;
use terminal::{ask, choose};

static PRIMARY: LazyLock<Mutex<HashMap<PathBuf, Option<String>>>> = LazyLock::new(Default::default);
pub fn clear() {
    PRIMARY.lock().unwrap().clear()
}
pub fn resolve(path: &str) -> Option<String> {
    if path.is_empty() {
        return None;
    }
    let path = PathBuf::from(absolute(path).ok()?);
    if !path.is_dir() {
        return None;
    }
    let root = path.ancestors().find(|p| p.join(".git").exists())?;
    if let Some(found) = PRIMARY.lock().ok()?.get(root) {
        return found.clone();
    }
    let result = primary(root.to_str()?).ok();
    let mut cache = PRIMARY.lock().ok()?;
    if cache.len() >= 512 {
        cache.clear()
    }
    cache.insert(root.to_owned(), result.clone());
    result
}
fn paths() -> String {
    support::run("zoxide", &["query", "-l"]).unwrap_or_default()
}
pub fn discover() -> Vec<String> {
    let mut seen = HashSet::new();
    paths()
        .lines()
        .filter_map(resolve)
        .filter(|s| seen.insert(s.clone()))
        .collect()
}
pub fn short(path: &str) -> String {
    path.strip_prefix(&format!("{}/", home().display()))
        .map(|s| format!("~/{s}"))
        .unwrap_or_else(|| path.to_owned())
}
pub fn add(clone: bool) -> App<Option<String>> {
    let hint = Some("Enter select   Ctrl-Y use typed path or URL");
    let directory = if clone {
        println!("Loading GitHub repositories…");
        let repos = support::run(
            "gh",
            &[
                "repo",
                "list",
                "--limit",
                "200",
                "--json",
                "nameWithOwner",
                "-q",
                ".[].nameWithOwner",
            ],
        )
        .unwrap_or_default();
        let names = repos.lines().map(str::to_owned).collect::<Vec<_>>();
        let Some(name) = choose(
            usage::Action::PickClone,
            &names,
            "GitHub owner/repo or URL",
            hint,
        )?
        else {
            return Ok(None);
        };
        if !regex::Regex::new(r"\A(?:(?:https://github.com/|git@github.com:))?[\w.-]+/[\w.-]+\z")?
            .is_match(&name)
            || name.starts_with('-')
        {
            return Err("Use a GitHub URL or owner/repo".into());
        }
        let dest = home().join(
            name.rsplit('/')
                .next()
                .unwrap_or_default()
                .trim_end_matches(".git"),
        );
        let input = ask(&format!("Clone into [{}] › ", dest.display()))?;
        let path = match input.trim() {
            "" => dest,
            text if text.starts_with("~/") => home().join(&text[2..]),
            text => std::path::absolute(text)?,
        };
        if path.try_exists()? {
            return Err("Destination exists. Use a to add a local repo.".into());
        }
        if !Command::new("gh")
            .args(["repo", "clone", &name])
            .arg(&path)
            .status()?
            .success()
        {
            return Err("GitHub clone failed".into());
        }
        path.to_str().ok_or("Invalid checkout path")?.to_owned()
    } else {
        let paths = paths().lines().map(str::to_owned).collect::<Vec<_>>();
        let Some(s) = choose(usage::Action::PickAdd, &paths, "Local directory", hint)? else {
            return Ok(None);
        };
        s
    };
    clear();
    Ok(Some(
        resolve(&directory).ok_or("No Git checkout found at that path")?,
    ))
}
pub fn sync(repo: &str, pull: bool) -> App<String> {
    if !Path::new(repo).join(".git").exists() {
        return Err("Checkout no longer exists. Press r to refresh.".into());
    }
    println!("Fetching origin/main in {}…", short(repo));
    Ok(worktree::sync(Path::new(repo), pull)?)
}

pub fn launch(repo: &str) -> App<()> {
    if !Path::new(repo).join(".git").exists() {
        return Err("Checkout no longer exists. Press r to refresh.".into());
    }
    let id = rex(&[
        "new",
        "-c",
        repo,
        "--shell=none",
        "--",
        "/bin/zsh",
        "-lic",
        "_rexwt_start",
    ])?;
    jump(&id, "", "")
}
