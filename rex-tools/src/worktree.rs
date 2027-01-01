//! One-shot commands inherit the calling shell's environment and terminal.
//! Let the shell perform the final directory change and start Codex.
use super::*;
use std::path::Path;
use std::process::{Command, Stdio};

fn output(mut command: Command) -> Result<String> {
    let result = command
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| e.to_string())?;
    if !result.status.success() {
        return Err(format!(
            "{} failed ({})",
            command.get_program().to_string_lossy(),
            result.status
        ));
    }
    String::from_utf8(result.stdout)
        .map(|s| s.trim_end_matches('\n').to_owned())
        .map_err(|e| e.to_string())
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir).args(args);
    output(cmd)
}

pub fn sync(repo: &Path, pull: bool) -> Result<String> {
    let run = |args: &[&str]| git(repo, args);
    run(&[
        "fetch",
        "--no-tags",
        "origin",
        "refs/heads/main:refs/remotes/origin/main",
    ])?;
    if !pull {
        return Ok("Fetched origin/main".into());
    }
    if run(&["branch", "--show-current"])? != "main" {
        return Ok("Fetched only · primary checkout isn't on main".into());
    }
    if !run(&["status", "--porcelain"])?.is_empty() {
        return Ok("Fetched only · main has local changes".into());
    }
    let before = run(&["rev-parse", "HEAD"])?;
    let target = run(&["rev-parse", "refs/remotes/origin/main"])?;
    if before == target {
        return Ok("Main is up to date".into());
    }
    let counts = run(&[
        "rev-list",
        "--left-right",
        "--count",
        &format!("{before}...{target}"),
    ])?;
    let numbers: Vec<_> = counts.split_whitespace().collect();
    let [ahead, behind] = numbers.as_slice() else {
        return Err("Invalid revision counts".into());
    };
    if *ahead != "0" {
        return Ok(if *behind == "0" {
            "Fetched only · main is ahead"
        } else {
            "Fetched only · main has diverged"
        }
        .into());
    }
    if run(&["branch", "--show-current"])? != "main"
        || run(&["rev-parse", "HEAD"])? != before
        || !run(&["status", "--porcelain"])?.is_empty()
    {
        return Err("Checkout changed during fetch".into());
    }
    run(&["merge", "--ff-only", "--no-autostash", &target])?;
    Ok(format!(
        "Updated main by {behind} commit{}",
        if *behind == "1" { "" } else { "s" }
    ))
}

pub fn checkout(
    repo: &Path,
    branch: &str,
    base: &str,
    existing: &str,
    task: Option<TaskId<'_>>,
    parent: Option<TaskId<'_>>,
) -> Result<String> {
    let root = if existing.is_empty() {
        let sha = git(
            repo,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{base}^{{commit}}"),
            ],
        )?;
        let mut cmd = Command::new("/bin/zsh");
        let home = std::env::var_os("HOME").ok_or("Missing HOME")?;
        // The stowed gwt needs no interactive plugins or prompt setup.
        // Keep login-shell discovery for standalone and custom installations.
        if Path::new(&home).join(".shell/functions.bash").is_file() {
            cmd.args([
                "-fc",
                r#"source "$HOME/.shell/functions.bash" && gwt "$1" --new "$2""#,
            ]);
        } else {
            cmd.args(["-lic", r#"gwt "$1" --new "$2""#]);
        }
        let terminal = std::env::current_dir().map_err(|e| e.to_string())?;
        let same_repo = support::primary(".").is_ok_and(|p| Path::new(&p) == repo);
        cmd.current_dir(if same_repo { &terminal } else { repo })
            .env("GWT_TERMINAL_CWD", &terminal)
            .env("GWT_TASK", task.map_or("", |id| id.0))
            .env("GWT_PARENT_TASK", parent.map_or("", |id| id.0))
            .env(
                "GWT_PARENT_PANE",
                std::env::var("REX_WORKTREE_SOURCE").unwrap_or_else(|_| support::block()),
            )
            .args(["rex-project", branch, &sha]);
        let info = output(cmd)?;
        if !info.is_empty() {
            eprintln!("{info}")
        }
        let name = repo
            .file_name()
            .ok_or("Missing repository name")?
            .to_string_lossy();
        Path::new(&home)
            .join(".worktrees")
            .join(format!("{name}-{branch}"))
    } else {
        Path::new(existing).to_owned()
    };
    let primary = git(&root, &["worktree", "list", "--porcelain", "-z"])?;
    if git(&root, &["branch", "--show-current"])? != branch
        || primary
            .split('\0')
            .next()
            .and_then(|s| s.strip_prefix("worktree "))
            .map(Path::new)
            != Some(repo)
    {
        return Err(format!("Worktree changed. Inspect {}", root.display()));
    }
    root.into_os_string()
        .into_string()
        .map_err(|_| "Invalid worktree path".into())
}

fn slug(task: &str) -> String {
    task.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .take(4)
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase()
        .chars()
        .take(40)
        .collect::<String>()
        .trim_end_matches('-')
        .into()
}

fn arrange(project: &str, slug: &str, branch: &str) -> Result<String> {
    let block = std::env::var("REX_BLOCK").map_err(|_| "Missing Rex block")?;
    let rex = |args: &[&str]| {
        let mut cmd = Command::new("rex");
        cmd.args(args);
        output(cmd)
    };
    let sessions: V =
        serde_json::from_str(&rex(&["ls", "--json"])?).map_err(|_| "Invalid session list")?;
    let prefix = format!("{project}/");
    let neighbor = list(&sessions["sessions"]).iter().rev().find(|s| {
        let label = string(&s["label"]);
        let label = label
            .split_once(" · ")
            .filter(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .map_or(label, |(_, s)| s);
        label.starts_with(&prefix)
    });
    let rename = |name: &str| rex(&["session", "rename", &block, &format!("{prefix}{name}")]);
    if slug.is_empty() || rename(slug).is_err() {
        rename(branch)?;
    }
    if let Some(id) = neighbor.and_then(|s| s["session_id"].as_str()) {
        if rex(&["session", "move", &block, "--after", id]).is_err() {
            eprintln!("Could not group Rex session")
        }
    }
    let cwd = std::env::var("PWD").map_err(|_| "Missing shell directory")?;
    rex(&[
        "split",
        "-s",
        &block,
        "-b",
        &block,
        "--split=below",
        "--ratio",
        "30",
        "--focus=false",
        "-c",
        &cwd,
    ])?;
    Ok(String::new())
}

pub fn run(args: &[String]) -> Result<String> {
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["slug"] => slug_from_stdin(),
        ["arrange", project, short, branch] => arrange(project, short, branch),
        ["checkout", repo, branch, base, root] => {
            checkout(Path::new(repo), branch, base, root, None, None)
        }
        [op @ ("fetch" | "pull"), repo] => sync(Path::new(repo), *op == "pull"),
        _ => Err("Unknown Rex worktree command".into()),
    }
}

#[expect(clippy::disallowed_methods, reason = "Worktree slug data stream")]
fn slug_from_stdin() -> Result<String> {
    use std::io::Read;
    let mut text = String::new();
    io::stdin()
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    Ok(slug(&text))
}

#[test]
fn standalone_names() {
    assert_eq!(
        slug(" ⚡Implement...this in RUST today!"),
        "implement-this-in-rust"
    );
    assert_eq!(slug("?!"), "");
    assert_eq!(slug(&"a".repeat(80)), "a".repeat(40));
}
