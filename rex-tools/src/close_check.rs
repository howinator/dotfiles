//! Read-only close preflight and the index reservation for final removal.
//! Closing a tab and removing a checkout each require fresh evidence.
use super::*;
use registry as db;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;
use support::*;

pub struct Checkout {
    pub branch: String,
    pub identity: String,
    pub keep: String,
    pub warning: String,
}

fn managed(root: &str) -> bool {
    let dir = home().join(".worktrees");
    let dir = dir.canonicalize().unwrap_or(dir);
    Path::new(root) != dir && Path::new(root).starts_with(dir)
}

pub fn under(path: &str, root: &str) -> bool {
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

fn keep_reason(data: &V, task: &V, root: &str, branch: &str, top: &str, repo: &str) -> App<String> {
    if !managed(root) {
        return Ok("not a managed worktree".into());
    }
    if top != root || absolute(repo)? == root {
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

// Cleanup needs an unambiguous commit. Git can warn and still return
// success when, for example, a tag shadows a branch of the same name.
fn commit(repo: &str, revision: &str) -> App<String> {
    let result = capture(
        Command::new("git").current_dir(repo).args([
            "-c",
            "core.warnAmbiguousRefs=true",
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{revision}^{{commit}}"),
        ]),
        None,
        6,
    )?;
    let oid = result.out.trim();
    if !result.status.success()
        || !result.err.is_empty()
        || !matches!(oid.len(), 40 | 64)
        || !oid.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(format!("missing or ambiguous Git revision {revision}").into());
    }
    Ok(oid.to_owned())
}

// A stale monitor can leave ordinary H entries marked fsmonitor-valid.
// Check both content and the tracked executable bit even when the
// repository normally suppresses mode changes. Apply this to removal too.
pub(super) fn cleanup_git(dir: &str) -> Command {
    let mut git = Command::new("git");
    git.current_dir(dir).args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.fileMode=true",
        "-c",
        "core.untrackedCache=false",
    ]);
    git
}

// Git status and unforced worktree removal both trust index flags. With
// ls-files -v, ordinary cached entries have an uppercase H. Lowercase
// means assume-unchanged, S means skip-worktree. Reject unknown states too.
fn verify_index(root: &str) -> App<()> {
    let result = capture_bytes(
        cleanup_git(root).args(["ls-files", "--cached", "-v", "-z"]),
        None,
        6,
    )?;
    if !result.status.success() || !result.stderr.is_empty() {
        return Err("cannot verify Git index".into());
    }
    for entry in result.stdout.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        if !entry.starts_with(b"H ") {
            return Err("cannot verify tracked files · check git ls-files -v for assume-unchanged or skip-worktree".into());
        }
    }
    Ok(())
}

// A pending index can contain the only staged copy even when both
// status checks are clean. Inspect the linked checkout's own Git directory.
fn unlocked_admin(root: &str) -> App<String> {
    let admin = git(root, &["rev-parse", "--absolute-git-dir"])?;
    for (name, reason) in [
        ("locked", "worktree is locked"),
        (
            "index.lock",
            "pending Git index transaction · let Git finish and inspect index.lock",
        ),
    ] {
        match Path::new(&admin).join(name).symlink_metadata() {
            Ok(_) => return Err(reason.into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(admin)
}

fn identity(root: &str, task: &V, branch: &str, repo: &str, admin: &str) -> App<String> {
    use std::os::unix::fs::MetadataExt;
    let dir = Path::new(root).symlink_metadata()?;
    let file = Path::new(root).join(".git").symlink_metadata()?;
    if !dir.is_dir() || !file.is_file() {
        return Err("checkout changed".into());
    }
    verify_index(root)?;
    let head = commit(root, "HEAD")?;
    // HEAD as a base means the primary checkout's HEAD, never the
    // candidate branch itself. Missing/stale local refs fail closed.
    let base = if yes(task) {
        field(task, "base")?
    } else {
        "HEAD"
    };
    let base_oid = commit(repo, base)?;
    git(repo, &["merge-base", "--is-ancestor", &head, &base_oid])
        .map_err(|_| format!("cannot verify work merged into {base}"))?;
    Ok(json!([
        branch,
        dir.dev(),
        dir.ino(),
        file.ino(),
        file.ctime(),
        file.ctime_nsec(),
        admin,
        head
    ])
    .to_string())
}

// The real index is authoritative for staged changes, but even without
// fsmonitor it can skip reading a modified file with unchanged size/mtime.
// Require a second clean status against HEAD with no cached stat entries.
// Never refresh or replace the user's index to force a content check.
fn clean_status(mut git: Command) -> App<bool> {
    let result = capture(
        git.args([
            "--no-optional-locks",
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=normal",
            "--ignore-submodules=none",
        ]),
        None,
        6,
    )?;
    if !result.status.success() || !result.err.is_empty() {
        return Err("Git status unavailable".into());
    }
    Ok(result.out.is_empty())
}

fn private_index(dir: &str, index: &Path) -> Command {
    let mut git = cleanup_git(dir);
    git.env("GIT_INDEX_FILE", index)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.splitIndex=false",
            "-c",
            "core.sparseCheckout=false",
            "-c",
            "core.ignoreStat=false",
        ]);
    git
}

fn read_head(root: &str, index: &Path) -> App<()> {
    let result = capture(
        private_index(root, index).args(["read-tree", "--no-sparse-checkout", "HEAD"]),
        None,
        6,
    )?;
    if !result.status.success() || !result.err.is_empty() || !index.symlink_metadata()?.is_file() {
        return Err("cannot build a fresh Git index".into());
    }
    Ok(())
}

fn clean_against_head(root: &str) -> App<bool> {
    let dir = tempfile::tempdir()?;
    let index = dir.path().join("index");
    read_head(root, &index)?;
    clean_status(private_index(root, &index))
}

// Reserve Git's actual writer lock without replacing an existing transaction.
// Git's unforced removal runs its own status. Give that status a HEAD index
// which has never been refreshed, so it must inspect contents at removal.
// Never use this private index to decide whether the real index is clean.
pub(super) fn with_removal_index<T>(
    root: &str,
    repo: &str,
    task: &V,
    expected: &str,
    remove: impl FnOnce(Command) -> App<T>,
) -> App<T> {
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::io::Seek;
    use std::os::unix::fs::MetadataExt;
    let admin = unlocked_admin(root)?;
    let lock = Path::new(&admin).join("index.lock");
    let staging = tempfile::tempdir_in(&admin)?;
    let index = staging.path().join("index");
    read_head(root, &index)?;
    let file = fs::File::from(rustix::fs::open(
        &index,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )?);
    let fingerprint = || -> std::io::Result<_> {
        let mut reader = &file;
        reader.rewind()?;
        let mut hash = Sha256::new();
        std::io::copy(&mut reader, &mut hash)?;
        Ok(hash.finalize())
    };
    let contents = fingerprint()?;
    fs::hard_link(&index, &lock)
        .map_err(|e| format!("cannot reserve Git index.lock · inspect pending Git work ({e})"))?;
    drop(staging);
    // Keep the inode open until Git exits. If the lock was replaced or
    // written in place, leave it for recovery even on a failed removal.
    let unchanged = || {
        fingerprint().is_ok_and(|digest| digest == contents)
            && file.metadata().is_ok_and(|held| {
                lock.symlink_metadata()
                    .is_ok_and(|current| held.dev() == current.dev() && held.ino() == current.ino())
            })
    };
    let result = (|| {
        let head = git(root, &["symbolic-ref", "--quiet", "HEAD"])?;
        let branch = head.strip_prefix("refs/heads/").ok_or("branch changed")?;
        if git(root, &["rev-parse", "--absolute-git-dir"])? != admin
            || identity(root, task, branch, repo, &admin)? != expected
            || !clean_status(cleanup_git(root))?
            || !unchanged()
        {
            return Err("checkout or index changed during removal".into());
        }
        remove(private_index(repo, &lock))
    })();
    if let Err(error) = result {
        if !unchanged() || fs::remove_file(&lock).is_err() {
            return Err(
                format!("{error} · inspect pending Git index at {}", lock.display()).into(),
            );
        }
        return Err(error);
    }
    result
}

// These affect repository discovery, index selection or the object store.
// Refuse to authorize cleanup in a redirected Git context. The explicit
// private indexes above are scoped to individual child commands.
fn git_override() -> Option<String> {
    [
        "GIT_INDEX_FILE",
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_GRAFT_FILE",
        "GIT_SHALLOW_FILE",
        "GIT_REPLACE_REF_BASE",
        "GIT_CONFIG",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ]
    .into_iter()
    .find(|name| std::env::var_os(name).is_some())
    .map(|name| format!("Git environment override · unset {name} and review again"))
}

pub fn warning(root: &str) -> String {
    if root.is_empty() {
        return String::new();
    }
    if let Some(reason) = git_override() {
        return reason;
    }
    match clean_status(cleanup_git(root)) {
        Ok(false) => "Uncommitted changes".into(),
        Err(_) => "Git status unavailable".into(),
        Ok(true) => match clean_against_head(root) {
            Ok(true) => String::new(),
            Ok(false) => {
                "Uncommitted changes detected with a fresh Git index · compare files with HEAD"
                    .into()
            }
            Err(_) => "cannot verify tracked contents with a fresh Git index".into(),
        },
    }
}

pub fn checkout_info(data: &V, task: &V, root: &str) -> Checkout {
    if root.is_empty() {
        return Checkout {
            branch: String::new(),
            identity: String::new(),
            keep: "not a managed worktree".into(),
            warning: String::new(),
        };
    }
    if let Some(reason) = git_override() {
        return Checkout {
            branch: "Unavailable".into(),
            identity: String::new(),
            keep: reason.clone(),
            warning: reason,
        };
    }
    let head = git(
        root,
        &[
            "rev-parse",
            "--show-toplevel",
            "--symbolic-full-name",
            "HEAD",
        ],
    );
    let mut branch = "Unavailable";
    let evidence = (|| -> App<String> {
        let (top, head) = head
            .as_deref()
            .ok()
            .and_then(|s| s.rsplit_once('\n'))
            .ok_or("could not verify branch")?;
        branch = head.strip_prefix("refs/heads/").unwrap_or_default();
        let repo = primary(root)?;
        let reason = keep_reason(data, task, root, branch, top, &repo)?;
        if !reason.is_empty() {
            return Err(reason.into());
        }
        identity(root, task, branch, &repo, &unlocked_admin(root)?)
    })();
    let (token, mut keep) = match evidence {
        Ok(id) => (id, String::new()),
        Err(e) => (String::new(), e.to_string()),
    };
    let warning = warning(root);
    // A fresh index may expose an edit hidden by index flags. Keep the
    // specific reason alongside the dirty confirmation in that case.
    if keep.is_empty() && !warning.is_empty() {
        keep = warning.clone()
    }
    Checkout {
        identity: token,
        branch: branch.to_owned(),
        keep,
        warning,
    }
}

pub(super) fn display_root(root: &str) -> String {
    if root.contains(char::is_control) || root.contains('\\') {
        format!("{root:?}")
    } else {
        root.to_owned()
    }
}

fn open_files(output: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    let mut pid = "";
    let mut fd = "";
    output.split('\0').filter_map(move |item| {
        let field = item.trim_start_matches('\n');
        if let Some(process) = field.strip_prefix('p') {
            pid = process;
            fd = "";
        } else if let Some(number) = field.strip_prefix('f') {
            fd = number;
        } else if let Some(name) = field.strip_prefix('n').filter(|s| s.starts_with('/')) {
            return Some((pid, fd, name));
        }
        None
    })
}

pub fn in_use(root: &str) -> App<bool> {
    use rustix::fs::{open, Mode, OFlags};
    use std::os::fd::AsRawFd;

    // lsof escapes control bytes, backslashes and (depending on locale)
    // non-ASCII bytes. For such roots, learn the exact spelling from our
    // own directory descriptor in the same scan. Never guess an encoding.
    let probe = if root
        .bytes()
        .any(|b| !(b' '..=b'~').contains(&b) || b == b'\\')
    {
        Some(open(
            root,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?)
    } else {
        None
    };
    let output = capture(
        Command::new("lsof").env("LC_ALL", "C").args([
            "-nP",
            "-u",
            &rustix::process::getuid().as_raw().to_string(),
            "-Fpfn0",
        ]),
        None,
        6,
    )?;
    if !output.status.success() || !output.err.is_empty() {
        return Err("incomplete lsof scan".into());
    }

    let own_pid = std::process::id().to_string();
    let own_fd = probe.as_ref().map(|file| file.as_raw_fd().to_string());
    let is_probe = |pid: &str, fd: &str| pid == own_pid && Some(fd) == own_fd.as_deref();
    let displayed = if probe.is_some() {
        open_files(&output.out)
            .find(|(pid, fd, _)| is_probe(pid, fd))
            .ok_or("missing worktree descriptor in lsof scan")?
            .2
    } else {
        root
    };
    let mut cwd = false;
    let mut descriptor = false;
    for (pid, fd, name) in open_files(&output.out) {
        if is_probe(pid, fd) {
            continue;
        }
        cwd |= fd == "cwd";
        descriptor |= fd.starts_with(|c: char| c.is_ascii_digit());
        if Path::new(name).starts_with(displayed) {
            return Ok(true);
        }
    }
    if !cwd || !descriptor {
        return Err("incomplete lsof scan".into());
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
