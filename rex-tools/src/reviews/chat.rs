//! Opening an existing fork is navigation only. No review worker, project
//! task, delivery or merge authorization is created here.
use super::*;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};

pub fn label(job: &V) -> &'static str {
    if active(job) {
        "Codex after review"
    } else {
        "Open reviewer in Codex"
    }
}

fn rollout(root: &Path, thread: &str, parent: &str) -> App<PathBuf> {
    let suffix = format!("-{thread}.jsonl");
    let mut directories = vec![root.join("sessions")];
    for _ in 0..3 {
        let mut next = vec![];
        for directory in directories {
            for entry in directory.read_dir()? {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    next.push(entry.path());
                }
            }
        }
        directories = next;
    }
    let mut found = None;
    for directory in directories {
        for entry in directory.read_dir()? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with("rollout-") && name.ends_with(&suffix) {
                if found.is_some() || !entry.file_type()?.is_file() {
                    return Err("Ambiguous rollout".into());
                }
                found = Some(entry.path());
            }
        }
    }
    let path = found.ok_or("No rollout")?;
    let first = BufReader::new(File::open(&path)?)
        .lines()
        .next()
        .ok_or("Empty rollout")??;
    let event: V = serde_json::from_str(&first)?;
    let meta = &event["payload"];
    if meta["id"] != thread || meta["forked_from_id"] != parent {
        return Err("Wrong fork".into());
    }
    Ok(path)
}

fn verify_fork(job: &V) -> App<PathBuf> {
    let thread = string(&job["thread"]);
    let parent = field(&job["agent"], "thread")?;
    if !agents::uuid(thread) || thread == parent {
        return Err("No independent reviewer thread. Press i for the report.".into());
    }
    rollout(&routing::codex()?, thread, parent).map_err(|_| {
        format!(
            "Reviewer thread missing or unverifiable ({}). Report retained.",
            &thread[..8]
        )
        .into()
    })
}

fn require_idle(thread: &str) -> App<()> {
    let path = routing::codex()?
        .join("thread-writer-locks")
        .join(format!("{thread}.lock"));
    match File::open(path) {
        Ok(file) => file
            .try_lock()
            .map_err(|_| "Reviewer thread in use. Wait for its writer to exit.".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn run_git(dir: &Path, args: &[&str], timeout: u64) -> App<String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir).env("GIT_TERMINAL_PROMPT", "0");
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
    ] {
        cmd.env_remove(name);
    }
    checked(
        cmd.args(["-c", "core.hooksPath=/dev/null"]).args(args),
        None,
        timeout,
    )
}

fn validate(root: &Path, head: &str) -> App<()> {
    if !root.is_dir() {
        return Err(
            "Reviewer checkout missing. Close the reviewer tab before reopening chat.".into(),
        );
    }
    let meta = root.join(".git");
    if root.is_symlink()
        || !meta.is_dir()
        || meta.is_symlink()
        || run_git(root, &["rev-parse", "HEAD"], 6)? != head
        || !run_git(root, &["branch", "--show-current"], 6)?.is_empty()
        || !run_git(
            root,
            &["status", "--porcelain", "--untracked-files=normal"],
            6,
        )?
        .is_empty()
    {
        return Err(format!(
            "Reviewer checkout changed. Restore {} to detached {}.",
            root.display(),
            &head[..12]
        )
        .into());
    }
    Ok(())
}

fn checkout(p: &V, job: &V, dir: &Path, head: &str, url: &str) -> App<PathBuf> {
    let root = dir.join("checkout");
    if !root.try_exists()? {
        let temp = tempfile::tempdir_in(dir)?;
        let repo = temp.path();
        run_git(repo, &["init", "-q"], 6)?;
        let mut sources = BTreeSet::new();
        for task in list(&p["tasks"]) {
            if list(&job["owners"]).contains(&task["id"]) {
                let path = field(task, "repo")?;
                if Path::new(path).is_absolute() && Path::new(path).is_dir() {
                    sources.insert(path);
                }
            }
        }
        let remote = format!("{}.git", url.split_once("/pull/").ok_or("Invalid PR")?.0);
        // The branch may have moved. Fetch the exact reviewed object.
        let fetched = sources.into_iter().chain([remote.as_str()]).any(|source| {
            run_git(
                repo,
                &[
                    "-c",
                    "credential.helper=",
                    "-c",
                    "credential.helper=!gh auth git-credential",
                    "fetch",
                    "--no-tags",
                    "--",
                    source,
                    head,
                ],
                60,
            )
            .is_ok()
        });
        if !fetched {
            return Err(format!(
                "Reviewed revision unavailable ({}). Check local Git and GitHub access.",
                &head[..12]
            )
            .into());
        }
        run_git(repo, &["checkout", "-q", "--detach", head], 6)?;
        validate(repo, head)?;
        fs::rename(repo, &root)?;
    }
    validate(&root, head)?;
    Ok(root)
}

fn still_current(p: &V, sid: &str, job: &V, key: &str) -> App<()> {
    let now = &p["reviews"][key];
    if p["sid"] != sid
        || active(now)
        || !yes(&now["summary"])
        || ["thread", "head", "url", "agent", "chat_window"]
            .iter()
            .any(|k| now[*k] != job[*k])
    {
        return Err("Review changed. Reopen the report.".into());
    }
    Ok(())
}

pub fn open(pid: &str, key: &str, client: &str) -> App<()> {
    if client.is_empty() {
        return Err("No initiating device. Reload Overview bindings and retry.".into());
    }
    let data = db::data()?;
    let p = &data[pid];
    let dir = db::dir(p)?.join("review-chats").join(db::key(&json!(key))?);
    private(&dir)?;
    // Serialize presses on multiple devices without blocking registry edits
    // during the Git fetch or terminal startup.
    let guard = lock(&dir.join("launch.lock"), true)?;
    let data = db::data()?;
    let p = &data[pid];
    let sid = field(p, "sid")?;
    let job = &p["reviews"][key];
    if active(job) {
        return Err(format!("{} · Press c when finished", describe(job)).into());
    }
    if !yes(&job["summary"]) {
        return Err("No completed reviewer conversation. Press i for the report.".into());
    }
    let url = field(job, "url")?;
    let head = field(job, "head")?;
    let (_, _, number) = github::coordinates(url)?;
    if !github::oid(head) {
        return Err("Invalid reviewed revision".into());
    }
    let path = verify_fork(job)?;
    let thread = field(job, "thread")?;
    let mut window = string(&job["chat_window"]).to_owned();
    let mut block = None;
    if !window.is_empty() && windows(sid)?.get(&window).is_some() {
        block = Some(routing::reviewer_block(sid, &window, &path)?);
        validate(&dir.join("checkout"), head)?;
    } else {
        require_idle(thread)?;
        let root = checkout(p, job, &dir, head, url)?;
        let root = root.to_str().ok_or("Invalid checkout path")?;
        still_current(&db::data()?[pid], sid, job, key)?;
        verify_fork(job)?;
        require_idle(thread)?;
        let label = format!("Reviewer #{number} · {}", &head[..8]);
        let opened = rex_json(&[
            "window",
            "new",
            "-s",
            sid,
            &label,
            "--focus=false",
            "--json",
            "-c",
            root,
            "--shell=none",
            "--",
            "/bin/zsh",
            "-lic",
            // Bypass the login shell's codex function. We already supply
            // --no-daemon and want exactly the reviewed launch arguments.
            r#"exec command codex "$@""#,
            "rex-reviewer",
            "--no-daemon",
            "resume",
            "--include-non-interactive",
            "-C",
            root,
            "-s",
            "read-only",
            "-a",
            "never",
            "--disable",
            "hooks",
            "--disable",
            "apps",
            "--disable",
            "plugins",
            "-c",
            r#"developer_instructions="Discuss this review only. No inherited permissions, merge authorization, feedback delivery or project actions.""#,
            thread,
        ])?;
        window = field(&opened, "window_id")?.to_owned();
        db::edit(|data| {
            let p = db::current(data, pid)?;
            still_current(p, sid, job, key)?;
            p["reviews"][key]["chat_window"] = json!(window);
            Ok(())
        })?;
    }
    drop(guard);
    navigation::select_window(sid, &window, Some(client))?;
    if let Some(id) = block {
        rex(&["-C", client, "focus", "-s", sid, &id])?;
    }
    Ok(())
}
